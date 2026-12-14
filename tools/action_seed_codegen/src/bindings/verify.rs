//! Verify both existing WorldState and new Client API outlets against their actual owner bindings.
use super::audit::names;
use super::*;

const DERIVES: [&str; 11] = [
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
];

#[cfg(not(test))]
fn parse_generated_type(generated: &str) -> Result<Type, String> {
    syn::parse_str::<Type>(generated).map_err(|e| e.to_string())
}

#[cfg(test)]
fn parse_generated_type(generated: &str) -> Result<Type, String> {
    use std::collections::HashMap;
    thread_local! {
        static TYPE_CACHE: RefCell<HashMap<String, Result<Type, String>>> = RefCell::new(HashMap::new());
    }
    if let Some(cached) = TYPE_CACHE.with(|cache| cache.borrow().get(generated).cloned()) {
        return cached;
    }
    let parsed = syn::parse_str::<Type>(generated).map_err(|e| e.to_string());
    TYPE_CACHE.with(|cache| {
        cache
            .borrow_mut()
            .insert(generated.to_owned(), parsed.clone());
    });
    parsed
}

impl Graph {
    pub(super) fn file_module(&self, file: &Path) -> Result<String, String> {
        if let Some(cached) = self.file_modules.borrow().get(file).cloned() {
            return cached;
        }
        let result = (|| {
            let depth = self
                .modules
                .values()
                .filter(|m| m.file == file)
                .map(|m| m.path.len())
                .min()
                .ok_or_else(|| format!("unloaded source {}", file.display()))?;
            let candidates = self
                .modules
                .iter()
                .filter(|(_, m)| m.file == file && m.path.len() == depth)
                .map(|(key, _)| key.clone())
                .collect::<Vec<_>>();
            if candidates.len() != 1 {
                return Err(format!("ambiguous declaration module {}", file.display()));
            }
            Ok(candidates[0].clone())
        })();
        self.file_modules
            .borrow_mut()
            .insert(file.to_owned(), result.clone());
        result
    }

    pub fn definition(&self, file: &Path, name: &str) -> Result<Identity, String> {
        let key = self.file_module(file)?;
        let node = self.modules[&key]
            .definitions
            .get(name)
            .ok_or("declaration identity missing")?;
        let [Definition::Type(id)] = node.as_slice() else {
            return Err("ambiguous declaration identity".into());
        };
        Ok(id.clone())
    }

    pub fn verify_derives(&self, file: &Path, attributes: &[syn::Attribute]) -> Result<(), String> {
        let module = self.file_module(file)?;
        self.verify_module_derives(&module, attributes)
    }

    pub(super) fn verify_module_derives(
        &self,
        module: &str,
        attributes: &[syn::Attribute],
    ) -> Result<(), String> {
        for attribute in attributes.iter().filter(|a| a.path().is_ident("cfg_attr")) {
            if attribute.to_token_stream().to_string()
                != "# [cfg_attr (feature = \"schema\" , derive (schemars :: JsonSchema))]"
            {
                return Err("unreviewed conditional derive binding".into());
            }
            let cache_key = (module.to_owned(), "#cfg_attr_schema".to_owned());
            let records = if let Some(cached) =
                self.verified_derives.borrow().get(&cache_key).cloned()
            {
                cached?
            } else {
                self.candidates.borrow_mut().push(BTreeMap::new());
                let outcome = {
                    let _capture = self.recording(true);
                    (|| {
                        let actual = self.resolve(
                            module,
                            &["schemars".into(), "JsonSchema".into()],
                            &mut BTreeSet::new(),
                        )?;
                        if actual != Target::External("schemars".into(), vec!["JsonSchema".into()])
                        {
                            return Err("schema derive binding redirected".into());
                        }
                        self.record(
                            format!("binding.derive.{module}.schema"),
                            format!("{actual:?}"),
                        );
                        Ok(())
                    })()
                };
                let captured = self
                    .candidates
                    .borrow_mut()
                    .pop()
                    .unwrap()
                    .into_iter()
                    .collect::<Vec<_>>();
                let entry = outcome.map(|()| captured);
                self.verified_derives
                    .borrow_mut()
                    .insert(cache_key, entry.clone());
                entry?
            };
            for (record_key, record_value) in records {
                self.store(record_key, record_value);
            }
        }
        for attribute in attributes.iter().filter(|a| a.path().is_ident("derive")) {
            let paths = attribute
                .parse_args_with(
                    syn::punctuated::Punctuated::<syn::Path, syn::Token![,]>::parse_terminated,
                )
                .map_err(|e| e.to_string())?;
            for path in paths {
                let name = path
                    .segments
                    .last()
                    .ok_or("empty derive")?
                    .ident
                    .to_string();
                if !DERIVES.contains(&name.as_str()) {
                    return Err(format!("unreviewed derive {name}"));
                }
                let derive_key = if path.segments.len() == 1 && path.leading_colon.is_none() {
                    name.clone()
                } else {
                    path.to_token_stream().to_string()
                };
                let cache_key = (module.to_owned(), derive_key);
                let records = if let Some(cached) =
                    self.verified_derives.borrow().get(&cache_key).cloned()
                {
                    cached?
                } else {
                    self.candidates.borrow_mut().push(BTreeMap::new());
                    let outcome = {
                        let _capture = self.recording(true);
                        if ["Serialize", "Deserialize"].contains(&name.as_str()) {
                            (|| {
                                let actual =
                                    self.resolve(module, &names(&path), &mut BTreeSet::new())?;
                                if actual != Target::External("serde".into(), vec![name.clone()])
                                    && actual
                                        != Target::External(
                                            "serde_derive".into(),
                                            vec![name.clone()],
                                        )
                                {
                                    return Err(format!(
                                        "derive binding redirected: {}",
                                        path.to_token_stream()
                                    ));
                                }
                                self.record(
                                    format!("binding.derive.{module}.{name}"),
                                    format!("{actual:?}"),
                                );
                                Ok(())
                            })()
                        } else {
                            // Builtin derives are allowed only without a competing
                            // imported/local macro binding. Unknown qualified names do
                            // not become builtin because their final segment matches.
                            (|| {
                                if path.segments.len() != 1 || path.leading_colon.is_some() {
                                    return Err(format!(
                                        "unreviewed qualified builtin derive {name}"
                                    ));
                                }
                                let binding = {
                                    let _query = self.recording(false);
                                    self.lookup(module, &name, false, &mut BTreeSet::new())?
                                };
                                match binding {
                                    Some(Target::Definition(id)) => {
                                        let owner = module_key(&id.package, &id.module);
                                        if self.modules[&owner].definitions[&id.name].iter().any(
                                            |definition| {
                                                matches!(definition, Definition::Macro(..))
                                            },
                                        ) {
                                            return Err(format!(
                                                "builtin derive macro shadowed: {name}"
                                            ));
                                        }
                                    }
                                    Some(Target::External(..)) => {
                                        return Err(format!(
                                            "opaque builtin derive namespace: {name}"
                                        ));
                                    }
                                    _ => {}
                                }
                                self.record(
                                    format!("binding.derive.{module}.{name}"),
                                    format!("compiler builtin {name}"),
                                );
                                Ok(())
                            })()
                        }
                    };
                    let captured = self
                        .candidates
                        .borrow_mut()
                        .pop()
                        .unwrap()
                        .into_iter()
                        .collect::<Vec<_>>();
                    let entry = outcome.map(|()| captured);
                    self.verified_derives
                        .borrow_mut()
                        .insert(cache_key, entry.clone());
                    entry?
                };
                for (record_key, record_value) in records {
                    self.store(record_key, record_value);
                }
            }
        }
        Ok(())
    }

    pub fn verify_export(
        &self,
        file: &Path,
        name: &str,
        generated: &str,
    ) -> Result<Identity, String> {
        self.verify_export_in(file, name, generated, &self.roots["oasis7_world_state"])
    }

    fn verify_export_in(
        &self,
        file: &Path,
        name: &str,
        generated: &str,
        outlet: &str,
    ) -> Result<Identity, String> {
        let original = self.definition(file, name)?;
        let ty = parse_generated_type(generated)?;
        let target = self.type_head(outlet, &ty, &mut BTreeSet::new())?;
        if target != Target::Definition(original.clone()) {
            return Err(format!("generated export redirected: {generated}"));
        }
        Ok(original)
    }

    fn type_identity(&self, key: &str, ty: &Type) -> Result<String, String> {
        match ty {
            Type::Array(array) => Ok(format!(
                "[{};{}]",
                self.type_identity(key, &array.elem)?,
                array.len.to_token_stream()
            )),
            Type::Path(path) => {
                let head = self.type_head(key, ty, &mut BTreeSet::new())?;
                let mut result = format!("{head:?}");
                if let PathArguments::AngleBracketed(args) =
                    &path.path.segments.last().unwrap().arguments
                {
                    for argument in &args.args {
                        let GenericArgument::Type(ty) = argument else {
                            return Err("unclosed type argument".into());
                        };
                        result.push_str(&format!("<{}>", self.type_identity(key, ty)?));
                    }
                }
                Ok(result)
            }
            _ => Err("unsupported field type identity".into()),
        }
    }

    pub fn verify_type(&self, file: &Path, original: &Type, generated: &str) -> Result<(), String> {
        self.verify_type_in(file, original, generated, &self.roots["oasis7_world_state"])
    }

    fn verify_type_in(
        &self,
        file: &Path,
        original: &Type,
        generated: &str,
        outlet: &str,
    ) -> Result<(), String> {
        let original_key = self.file_module(file)?;
        let original_identity = self.type_identity(&original_key, original)?;
        let can_cache_generated = self.recording.get() && self.candidates.borrow().is_empty();
        let cache_key = (outlet.to_owned(), generated.to_owned());
        let generated_identity = if can_cache_generated
            && let Some(cached) = self
                .verified_generated_types
                .borrow()
                .get(&cache_key)
                .cloned()
        {
            cached
        } else {
            let parsed = parse_generated_type(generated)?;
            let identity = self.type_identity(outlet, &parsed)?;
            if can_cache_generated {
                self.verified_generated_types
                    .borrow_mut()
                    .insert(cache_key, identity.clone());
            }
            identity
        };
        if original_identity != generated_identity {
            return Err(format!(
                "field type identity redirected in {}: {}",
                file.display(),
                original.to_token_stream()
            ));
        }
        Ok(())
    }

    pub fn verify_seed_export(
        &self,
        file: &Path,
        name: &str,
        generated: &str,
        outlet: &Path,
    ) -> Result<Identity, String> {
        self.verify_export_in(file, name, generated, &self.file_module(outlet)?)
    }

    pub fn verify_seed_type(
        &self,
        file: &Path,
        original: &Type,
        generated: &str,
        outlet: &Path,
    ) -> Result<(), String> {
        self.verify_type_in(file, original, generated, &self.file_module(outlet)?)
    }

    pub fn verify_seed_default(
        &self,
        original_file: &Path,
        original: &str,
        getter_file: &Path,
        getter: &str,
        outlet: &Path,
    ) -> Result<(), String> {
        self.verify_function(original_file, original)?;
        let old_module = self.file_module(original_file)?;
        let old = self.resolve(&old_module, &[original.into()], &mut BTreeSet::new())?;
        let new_module = self.file_module(getter_file)?;
        let outlet = self.file_module(outlet)?;
        let parts = getter.split("::").map(str::to_owned).collect::<Vec<_>>();
        let actual = self.resolve(&outlet, &parts, &mut BTreeSet::new())?;
        let Target::Definition(id) = actual else {
            return Err("seed default not a source function".into());
        };
        if id.file != getter_file || id.name != *parts.last().ok_or("empty getter")? {
            return Err("seed default owner redirected".into());
        }
        let item = self.modules[&new_module]
            .items
            .iter()
            .find(|item| matches!(item, Item::Fn(function) if function.sig.ident == id.name))
            .ok_or("seed default body missing")?;
        let Item::Fn(fun) = item else { unreachable!() };
        let [syn::Stmt::Expr(syn::Expr::Call(call), None)] = fun.block.stmts.as_slice() else {
            return Err("seed default must call only the original callback".into());
        };
        let syn::Expr::Path(path) = &*call.func else {
            return Err("seed default call shape".into());
        };
        let callee = path
            .path
            .segments
            .iter()
            .map(|p| p.ident.to_string())
            .collect::<Vec<_>>();
        if !fun.sig.inputs.is_empty()
            || !call.args.is_empty()
            || path.qself.is_some()
            || self.resolve(&new_module, &callee, &mut BTreeSet::new())? != old
        {
            return Err("seed default callback redirected".into());
        }
        self.pin_semantic_item(getter_file, item)?;
        self.record(
            format!("binding.seed_default.{getter}"),
            format!("{id:?} {}", item.to_token_stream()),
        );
        Ok(())
    }
    // Narrow owner-only string defaults. Prove the actual Serde callback
    // delegates to the exact borrowed getter, whose only source is a str
    // literal constant in the same module. No arbitrary allocating callback.
    pub fn verify_lease_quote_text_default(
        &self,
        file: &Path,
        field: &str,
    ) -> Result<String, String> {
        if file != Path::new("crates/oasis7_agent_api/src/legacy_economy.rs") {
            return Err("unexpected quote default owner".into());
        }
        let constant = match field {
            "resource_version" => "COGNITION_RESOURCE_VERSION_V1",
            "purpose" => "COGNITION_DEFAULT_PURPOSE",
            "scope" => "COGNITION_DEFAULT_SCOPE",
            "policy_revision" => "COGNITION_FIXED_UNIT_EXPERIMENTAL_POLICY_REVISION",
            "authority_context" => "COGNITION_LEGACY_AUTHORITY_CONTEXT",
            "world_binding" => "COGNITION_LEGACY_WORLD_BINDING",
            _ => return Err("unknown quote default field".into()),
        };
        let callback = format!("default_{field}");
        let getter = format!("lease_quote_{field}_default_v1");
        let exported = format!("oasis7_agent_api::legacy_economy::{getter}");
        self.verify_borrowed_text_default(file, &callback, &getter, constant, &exported)
    }

    pub fn verify_provider_text_default(
        &self,
        file: &Path,
        field: &str,
    ) -> Result<String, String> {
        if file != Path::new("crates/oasis7_agent_api/src/provider.rs") {
            return Err("unexpected provider default owner".into());
        }
        let constant = match field {
            "observation_schema_version" => "DEFAULT_PROVIDER_OBSERVATION_SCHEMA_VERSION",
            "action_schema_version" => "DEFAULT_PROVIDER_ACTION_SCHEMA_VERSION",
            _ => return Err("unknown provider default field".into()),
        };
        let callback = format!("default_{field}");
        let getter = format!("provider_{field}_default_v1");
        let exported = format!("oasis7_agent_api::{getter}");
        self.verify_borrowed_text_default(file, &callback, &getter, constant, &exported)
    }

    fn verify_borrowed_text_default(
        &self,
        file: &Path,
        callback: &str,
        getter: &str,
        constant: &str,
        exported: &str,
    ) -> Result<String, String> {
        self.verify_function(file, callback)?;
        let module = self.file_module(file)?;
        let outlet = self.file_module(Path::new(
            "crates/oasis7_client_api/src/action_seed/legacy_correlation_seed.rs",
        ))?;
        let get_fn = |name: &str| {
            self.modules[&module]
                .items
                .iter()
                .find_map(|item| match item {
                    Item::Fn(fun) if fun.sig.ident == name => Some(fun),
                    _ => None,
                })
                .ok_or_else(|| format!("missing quote default {name}"))
        };
        let original = get_fn(callback)?;
        let borrowed = get_fn(getter)?;
        let callback_ident = &original.sig.ident;
        let getter_ident = &borrowed.sig.ident;
        let constant_ident = syn::Ident::new(constant, proc_macro2::Span::call_site());
        let expected_original: syn::ItemFn = syn::parse_quote! {
            fn #callback_ident() -> String { #getter_ident().to_string() }
        };
        let expected_borrowed: syn::ItemFn = syn::parse_quote! {
            pub const fn #getter_ident() -> &'static str { #constant_ident }
        };
        for (actual, expected) in [
            (original, &expected_original),
            (borrowed, &expected_borrowed),
        ] {
            if actual.sig.to_token_stream().to_string()
                != expected.sig.to_token_stream().to_string()
                || actual.vis.to_token_stream().to_string()
                    != expected.vis.to_token_stream().to_string()
                || actual.block.to_token_stream().to_string()
                    != expected.block.to_token_stream().to_string()
            {
                return Err(format!("borrowed text default source changed: {callback}"));
            }
        }
        let actual = self.resolve(
            &outlet,
            &exported.split("::").map(str::to_owned).collect::<Vec<_>>(),
            &mut BTreeSet::new(),
        )?;
        let local = self.resolve(&module, &[getter.to_owned()], &mut BTreeSet::new())?;
        if actual != local {
            return Err("quote default getter redirected".into());
        }
        let constant_item = self.modules[&module]
            .items
            .iter()
            .find_map(|item| match item {
                Item::Const(value) if value.ident == constant => Some(value),
                _ => None,
            })
            .ok_or("missing quote default constant")?;
        if constant_item.ty.to_token_stream().to_string() != "& str"
            || !matches!(&*constant_item.expr, syn::Expr::Lit(value) if matches!(value.lit, syn::Lit::Str(_)))
        {
            return Err("quote default must be literal borrowed text".into());
        }
        Ok(exported.to_owned())
    }
}
