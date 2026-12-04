//! Lexical bindings actually referenced by the reviewed custom AST nodes.
//! Unrelated declarations/imports are not an approval dependency.
use super::effects::identity_for;
use super::*;
use syn::visit::{self, Visit};

#[derive(Default)]
struct Locals {
    names: BTreeSet<String>,
}
impl<'ast> Visit<'ast> for Locals {
    fn visit_pat_ident(&mut self, pat: &'ast syn::PatIdent) {
        let name = pat.ident.to_string();
        if !["None", "Some", "Ok", "Err"].contains(&name.as_str()) {
            self.names.insert(name);
        }
        visit::visit_pat_ident(self, pat);
    }
    fn visit_generic_param(&mut self, param: &'ast syn::GenericParam) {
        match param {
            syn::GenericParam::Type(ty) => {
                self.names.insert(ty.ident.to_string());
            }
            syn::GenericParam::Const(value) => {
                self.names.insert(value.ident.to_string());
            }
            _ => {}
        }
        visit::visit_generic_param(self, param);
    }
    fn visit_item_struct(&mut self, item: &'ast syn::ItemStruct) {
        self.names.insert(item.ident.to_string());
        visit::visit_item_struct(self, item);
    }
    fn visit_item_enum(&mut self, item: &'ast syn::ItemEnum) {
        self.names.insert(item.ident.to_string());
        visit::visit_item_enum(self, item);
    }
}

struct References<'a> {
    graph: &'a Graph,
    module: String,
    locals: BTreeSet<String>,
    error: Option<String>,
}
impl References<'_> {
    fn path(&self, path: &syn::Path) -> Result<(), String> {
        let parts = path
            .segments
            .iter()
            .map(|part| part.ident.to_string())
            .collect::<Vec<_>>();
        let first = parts.first().ok_or("empty semantic binding")?;
        if first == "Self" || (first == "self" && parts.len() == 1) {
            return Ok(());
        }
        if self.locals.contains(first) {
            if self
                .graph
                .lookup(&self.module, first, false, &mut BTreeSet::new())?
                .is_some()
            {
                return Err(format!("ambiguous semantic local/module binding: {first}"));
            }
            return Ok(());
        }
        let mut prefix = Vec::new();
        if path.leading_colon.is_some() {
            prefix.push("::".into())
        }
        prefix.push(first.clone());
        let mut target = self
            .graph
            .resolve(&self.module, &prefix, &mut BTreeSet::new())?;
        let mut at = 1;
        while at < parts.len() && matches!(target, Target::Module(_) | Target::External(_, _)) {
            target = self
                .graph
                .member(target, &parts[at], false, &mut BTreeSet::new())?
                .ok_or_else(|| format!("unresolved semantic path {}", path.to_token_stream()))?;
            at += 1;
        }
        self.graph.record(
            format!(
                "binding.semantic.{}.{}",
                self.module,
                path.to_token_stream()
            ),
            format!("{target:?} associated={:?}", &parts[at..]),
        );
        if let Target::Definition(id) = target {
            self.graph.reject_semantic_trait(&id)?;
            self.graph.pin_effect_type(&id)?;
            if at < parts.len() {
                self.graph
                    .effect_methods
                    .borrow_mut()
                    .entry(self.module.clone())
                    .or_default()
                    .insert(parts[at].clone());
            }
            let module = module_key(&id.package, &id.module);
            if let Some(item) = self.graph.modules[&module]
                .items
                .iter()
                .find(|item| matches!(item,Item::Fn(function) if function.sig.ident==id.name))
            {
                self.graph.pin_semantic_in(&module, item)?;
            }
        }
        Ok(())
    }
}
impl<'ast> Visit<'ast> for References<'_> {
    fn visit_path(&mut self, path: &'ast syn::Path) {
        if self.error.is_none() {
            self.error = self.path(path).err();
        }
        visit::visit_path(self, path);
    }
    fn visit_attribute(&mut self, _: &'ast syn::Attribute) {}
    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        self.graph
            .effect_methods
            .borrow_mut()
            .entry(self.module.clone())
            .or_default()
            .insert(call.method.to_string());
        visit::visit_expr_method_call(self, call);
    }
    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        if self.error.is_some() {
            return;
        }
        if let Err(error) = self
            .graph
            .audit_macro(&self.module, mac, &mut BTreeSet::new())
        {
            self.error = Some(error);
            return;
        }
        // The reviewed expression macro subset uses ordinary comma-separated
        // expressions. These arguments can call functions even though syn does
        // not visit opaque macro tokens on its own.
        match syn::parse::Parser::parse2(
            syn::punctuated::Punctuated::<syn::Expr, syn::Token![,]>::parse_terminated,
            mac.tokens.clone(),
        ) {
            Ok(expressions) => {
                for expression in expressions {
                    self.visit_expr(&expression)
                }
            }
            Err(_) => {
                self.error =
                    Some("custom semantic macro arguments need an explicit binding adapter".into())
            }
        }
    }
    fn visit_item_use(&mut self, _: &'ast syn::ItemUse) {
        self.error =
            Some("function-local semantic import needs an explicit binding adapter".into());
    }
}

impl Graph {
    pub fn pin_semantic_item(&self, file: &Path, item: &Item) -> Result<(), String> {
        self.pin_semantic_in(&self.file_module(file)?, item)
    }

    pub(super) fn pin_semantic_in(&self, module: &str, item: &Item) -> Result<(), String> {
        let ast = item.to_token_stream().to_string();
        let identity = format!("{module}:{}", blake3::hash(ast.as_bytes()));
        if !self.semantic_nodes.borrow_mut().insert(identity.clone()) {
            return Ok(());
        }
        self.record(format!("binding.semantic_node.{identity}"), ast);
        match item {
            Item::Struct(item) => {
                self.pin_effect_type(&identity_for(self, module, &item.ident.to_string())?)?;
            }
            Item::Enum(item) => {
                self.pin_effect_type(&identity_for(self, module, &item.ident.to_string())?)?;
            }
            _ => {}
        }
        let mut locals = Locals::default();
        locals.visit_item(item);
        // A declaration's own name is a real type binding, not a function local.
        match item {
            Item::Struct(item) => {
                locals.names.remove(&item.ident.to_string());
            }
            Item::Enum(item) => {
                locals.names.remove(&item.ident.to_string());
            }
            _ => {}
        }
        let mut visitor = References {
            graph: self,
            module: module.into(),
            locals: locals.names,
            error: None,
        };
        visitor.visit_item(item);
        match visitor.error {
            Some(error) => Err(format!("{error} in custom node {module}")),
            None => Ok(()),
        }
    }
}
