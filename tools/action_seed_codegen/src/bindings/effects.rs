//! Additional types constructed by reviewed custom serialization, not decoder fields.
use super::*;

pub(super) fn identity_for(graph: &Graph, module: &str, name: &str) -> Result<Identity, String> {
    match graph.lookup(module, name, false, &mut BTreeSet::new())? {
        Some(Target::Definition(id)) => Ok(id),
        _ => Err(format!(
            "custom type has no closed identity: {module}::{name}"
        )),
    }
}

impl Graph {
    pub fn audit_closed_effects(&self, mut closed: BTreeSet<Identity>) -> Result<(), String> {
        loop {
            let before = (
                self.effect_types.borrow().len(),
                self.effect_methods.borrow().clone(),
            );
            self.audit_effect_methods()?;
            closed.extend(self.effect_types.borrow().iter().cloned());
            self.audit_implementations(&closed)?;
            if before
                == (
                    self.effect_types.borrow().len(),
                    self.effect_methods.borrow().clone(),
                )
            {
                return Ok(());
            }
        }
    }

    pub(super) fn pin_effect_type(&self, id: &Identity) -> Result<(), String> {
        let module = module_key(&id.package, &id.module);
        let Some(item) = self.modules[&module].items.iter().find(|item| match item {
            Item::Struct(item) => item.ident == id.name,
            Item::Enum(item) => item.ident == id.name,
            Item::Type(item) => item.ident == id.name,
            _ => false,
        }) else {
            return Ok(());
        };
        if !self.effect_types.borrow_mut().insert(id.clone()) {
            return Ok(());
        }
        self.pin_semantic_in(&module, item)
            .map_err(|e| format!("{e} while closing effect type {id:?}"))
    }

    // Rust trait dispatch also considers traits imported through a glob. Bind
    // only traits with an actually used method which resolve in that lexical
    // scope; an unrelated name/import does not enter this contract.
    pub(super) fn audit_effect_methods(&self) -> Result<(), String> {
        let calls = self.effect_methods.borrow().clone();
        for (scope, methods) in calls {
            for (module, source) in &self.modules {
                for item in &source.items {
                    let Item::Trait(trait_) = item else {
                        continue;
                    };
                    if !trait_.items.iter().any(|item| matches!(item,
                        syn::TraitItem::Fn(method) if methods.contains(&method.sig.ident.to_string()))) {
                        continue;
                    }
                    let id = identity(source, trait_.ident.to_string());
                    if self.lookup(&scope, &id.name, false, &mut BTreeSet::new())?
                        == Some(Target::Definition(id.clone()))
                    {
                        self.record(
                            format!("binding.method_trait.{scope}.{module}.{}", id.name),
                            item.to_token_stream().to_string(),
                        );
                    }
                }
            }
            for import in self.modules[&scope]
                .imports
                .iter()
                .filter(|import| import.name.as_deref() == Some("_"))
            {
                let target = self.resolve(&scope, &import.path, &mut BTreeSet::new())?;
                match &target {
                    Target::External(package, path)
                        if package == "serde"
                            && [
                                vec!["Serialize".to_owned()],
                                vec!["ser".to_owned(), "Error".to_owned()],
                                vec!["de".to_owned(), "Error".to_owned()],
                            ]
                            .contains(path) => {}
                    Target::Definition(id) => {
                        let module = module_key(&id.package, &id.module);
                        let Some(Item::Trait(trait_)) = self.modules[&module].items.iter().find(
                            |item| matches!(item, Item::Trait(item) if item.ident == id.name),
                        ) else {
                            return Err(
                                "anonymous custom method import is not a closed trait".into()
                            );
                        };
                        if !trait_.items.iter().any(|item| {
                            matches!(item, syn::TraitItem::Fn(method)
                            if methods.contains(&method.sig.ident.to_string()))
                        }) {
                            continue;
                        }
                        self.record(
                            format!("binding.anonymous_method_trait.{scope}"),
                            trait_.to_token_stream().to_string(),
                        );
                    }
                    _ => {
                        return Err(format!(
                            "opaque anonymous custom method trait import in {scope}"
                        ));
                    }
                }
                self.record(
                    format!("binding.anonymous_method_import.{scope}"),
                    format!("{target:?} {}", import.semantic),
                );
            }
        }
        Ok(())
    }

    pub(super) fn pin_method_trait(&self, module: &str, path: &syn::Path) -> Result<(), String> {
        let mut parts = path
            .segments
            .iter()
            .map(|part| part.ident.to_string())
            .collect::<Vec<_>>();
        if path.leading_colon.is_some() {
            parts.insert(0, "::".into());
        }
        let target = self.resolve(module, &parts, &mut BTreeSet::new())?;
        if let Target::Definition(id) = &target {
            let owner = module_key(&id.package, &id.module);
            let Some(item) = self.modules[&owner]
                .items
                .iter()
                .find(|item| matches!(item, Item::Trait(trait_) if trait_.ident == id.name))
            else {
                return Err("custom method candidate does not resolve to a trait".into());
            };
            self.record(
                format!("binding.method_candidate_trait.{module}"),
                item.to_token_stream().to_string(),
            );
        }
        self.record(
            format!("binding.method_candidate_trait_route.{module}"),
            format!("{target:?}"),
        );
        Ok(())
    }

    pub(super) fn blanket_self(item: &syn::ItemImpl) -> bool {
        fn head(ty: &Type) -> Option<&syn::Ident> {
            match ty {
                Type::Path(path) if path.qself.is_none() && path.path.segments.len() == 1 => {
                    Some(&path.path.segments[0].ident)
                }
                Type::Reference(reference) => head(&reference.elem),
                Type::Paren(paren) => head(&paren.elem),
                _ => None,
            }
        }
        head(&item.self_ty).is_some_and(|name| {
            item.generics.params.iter().any(|parameter|
            matches!(parameter, syn::GenericParam::Type(parameter) if parameter.ident == *name))
        })
    }

    pub(super) fn has_effect_method(&self, item: &syn::ItemImpl) -> bool {
        let calls = self.effect_methods.borrow();
        item.items.iter().any(|item| {
            matches!(item, syn::ImplItem::Fn(method)
            if calls.values().any(|names| names.contains(&method.sig.ident.to_string())))
        })
    }

    pub(super) fn pin_called_methods(
        &self,
        module: &str,
        item: &syn::ItemImpl,
    ) -> Result<(), String> {
        let methods = self
            .effect_methods
            .borrow()
            .values()
            .flat_map(|names| names.iter().cloned())
            .collect::<BTreeSet<_>>();
        let mut called = item.clone();
        called.items.retain(|item| {
            matches!(item, syn::ImplItem::Fn(method)
            if methods.contains(&method.sig.ident.to_string()))
        });
        if !called.items.is_empty() {
            self.pin_semantic_in(module, &Item::Impl(called))?;
        }
        Ok(())
    }

    pub(super) fn reviewed_semantic_impl(&self, module: &str, item: &syn::ItemImpl) -> bool {
        let ast = item.to_token_stream().to_string();
        self.semantic_nodes
            .borrow()
            .contains(&format!("{module}:{}", blake3::hash(ast.as_bytes())))
    }
}

impl Graph {
    // Token trees are opaque to syn's ordinary visitor. The few attributes
    // present in invoked repository templates have explicit syntax contracts;
    // interpolation or a procedural attribute never becomes an inert token.
    pub(super) fn audit_macro_attributes(
        &self,
        module: &str,
        tokens: proc_macro2::TokenStream,
    ) -> Result<(), String> {
        use proc_macro2::{Delimiter, TokenTree};
        use syn::parse::Parser;
        let tokens = tokens.into_iter().collect::<Vec<_>>();
        let mut at = 0;
        while at < tokens.len() {
            if let TokenTree::Ident(name) = &tokens[at] {
                if ["mod", "trait"].contains(&name.to_string().as_str()) {
                    return Err(
                        "macro-emitted module/trait requires an explicit effect adapter".into(),
                    );
                }
                if name == "fn" {
                    let Some(TokenTree::Ident(method)) = tokens.get(at + 1) else {
                        if matches!(tokens.get(at + 1), Some(TokenTree::Group(group))
                            if group.delimiter() == Delimiter::Parenthesis)
                        {
                            at += 1;
                            continue;
                        }
                        let preceding = tokens[at.saturating_sub(4)..at]
                            .iter()
                            .cloned()
                            .collect::<proc_macro2::TokenStream>()
                            .to_string();
                        if preceding == "# [cfg (test)] # [test]" {
                            at += 1;
                            continue;
                        }
                        return Err("dynamic macro method name is not closed".into());
                    };
                    if self
                        .effect_methods
                        .borrow()
                        .values()
                        .any(|names| names.contains(&method.to_string()))
                    {
                        return Err(format!(
                            "macro-emitted custom method needs an explicit adapter: {method}"
                        ));
                    }
                }
                if name == "use" {
                    // Existing projection macros use a hygienic, non-renamed
                    // nominal $crate path inside an expression block. Aliases
                    // and globs could redirect subsequent emitted impls.
                    let tail = tokens[at + 1..]
                        .iter()
                        .take_while(
                            |token| !matches!(token, TokenTree::Punct(p) if p.as_char() == ';'),
                        )
                        .collect::<Vec<_>>();
                    if !matches!(tail.first(), Some(TokenTree::Punct(p)) if p.as_char() == '$')
                        || !matches!(tail.get(1), Some(TokenTree::Ident(id)) if id == "crate")
                        || tail.iter().any(|token| {
                            matches!(token,
                            TokenTree::Ident(id) if id == "as")
                                || matches!(token,
                            TokenTree::Punct(p) if p.as_char() == '*')
                        })
                    {
                        return Err(
                            "macro-emitted import is not a reviewed hygienic nominal path".into(),
                        );
                    }
                }
            }
            if matches!(&tokens[at], TokenTree::Punct(p) if p.as_char() == '#') {
                let Some(TokenTree::Group(group)) = tokens.get(at + 1) else {
                    return Err("unclassified macro attribute tokens".into());
                };
                if group.delimiter() != Delimiter::Bracket {
                    return Err("unclassified macro attribute delimiter".into());
                }
                let attribute_tokens = tokens[at..=at + 1].iter().cloned().collect();
                let attributes = syn::Attribute::parse_outer
                    .parse2(attribute_tokens)
                    .map_err(|_| "dynamic macro attribute needs an explicit adapter")?;
                for attribute in &attributes {
                    let rendered = attribute.to_token_stream().to_string();
                    if attribute.path().is_ident("derive") {
                        self.verify_module_derives(module, std::slice::from_ref(attribute))?;
                    } else if !["# [cfg (test)]", "# [test]", "# [repr (u16)]"]
                        .contains(&rendered.as_str())
                        && !attribute.path().is_ident("doc")
                    {
                        return Err(format!("unreviewed macro attribute: {rendered}"));
                    }
                }
                at += 2;
                continue;
            }
            if let TokenTree::Group(group) = &tokens[at] {
                self.audit_macro_attributes(module, group.stream())?;
            }
            at += 1;
        }
        Ok(())
    }
}
