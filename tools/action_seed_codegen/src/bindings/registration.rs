//! Narrow registration gates over the existing closed namespace graph.
use super::*;

impl Graph {
    /// Allocation profiles require the original std vec! binding.
    /// Reuse the closed macro namespace audit, including shadow/import checks.
    pub fn verify_std_vec(&self, file: &Path, mac: &syn::Macro) -> Result<(), String> {
        if !mac.path.is_ident("vec") {
            return Err("allocation profile requires unqualified std vec macro".into());
        }
        let module = self.file_module(file)?;
        let owner = &self.modules[&module];
        // Textual macro_rules bindings can reach a child declared after them.
        for depth in 0..=owner.path.len() {
            let scope = &self.modules[&module_key(&owner.package, &owner.path[..depth])];
            if scope.items.iter().any(|item| {
                matches!(item, Item::Macro(def) if def.ident.as_ref().is_some_and(|id| id == "vec")
                    && !test_only(&def.attrs))
            }) {
                return Err(format!(
                    "standard vec macro shadowed in {}",
                    scope.file.display()
                ));
            }
        }
        self.audit_macro(&module, mac, &mut BTreeSet::new())
    }

    /// Explicit Type::default calls may not be intercepted by an inherent or
    /// alternate-trait default in another production module. Derived field
    /// defaults are trait-qualified already; their derives are checked apart.
    pub fn verify_registration_default(&self, file: &Path, ty: &Type) -> Result<(), String> {
        self.verify_type(file, &syn::parse_quote!(Default), "core::default::Default")?;
        let scope = self.file_module(file)?;
        let wanted = self.type_head(&scope, ty, &mut BTreeSet::new())?;
        for (module, source) in &self.modules {
            for item in &source.items {
                let Item::Impl(implementation) = item else {
                    continue;
                };
                if test_only(&implementation.attrs)
                    || !implementation
                        .items
                        .iter()
                        .any(|item| matches!(item,syn::ImplItem::Fn(f) if f.sig.ident=="default"))
                {
                    continue;
                }
                let actual =
                    self.type_head(module, &implementation.self_ty, &mut BTreeSet::new())?;
                if actual != wanted {
                    continue;
                }
                let Some((_, trait_path, _)) = &implementation.trait_ else {
                    return Err(
                        "registration inherent default competes with original trait default".into(),
                    );
                };
                let actual_trait = self.type_head(
                    module,
                    &Type::Path(syn::TypePath {
                        qself: None,
                        path: trait_path.clone(),
                    }),
                    &mut BTreeSet::new(),
                )?;
                if actual_trait != Target::Builtin("core::default::Default".into()) {
                    return Err(
                        "registration alternate trait default competes with core Default".into(),
                    );
                }
            }
        }
        Ok(())
    }

    /// The registration constructors use only the original std text methods.
    /// Reuse the reviewed method-scope audit for these fixed method names.
    pub fn verify_registration_text_scope(&self, file: &Path) -> Result<(), String> {
        let module = self.file_module(file)?;
        self.audit_method_scope(
            &module,
            &module,
            &BTreeSet::from(["to_string".into(), "into".into()]),
            &mut BTreeSet::new(),
        )
    }
}
