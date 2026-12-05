//! Audit the actual implementation and macro bindings, including nested items.
use super::*;
use proc_macro2 as proc_macro_tokens;
use syn::visit::{self, Visit};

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
const STANDARD_MACROS: [&str; 28] = [
    "thread_local",
    "assert",
    "assert_eq",
    "assert_ne",
    "debug_assert",
    "debug_assert_eq",
    "debug_assert_ne",
    "vec",
    "format",
    "format_args",
    "write",
    "writeln",
    "print",
    "println",
    "eprint",
    "eprintln",
    "panic",
    "unreachable",
    "unimplemented",
    "todo",
    "matches",
    "cfg",
    "concat",
    "stringify",
    "env",
    "option_env",
    "include_bytes",
    "include_str",
];

fn names(path: &syn::Path) -> Vec<String> {
    let mut out = path
        .segments
        .iter()
        .map(|s| s.ident.to_string())
        .collect::<Vec<_>>();
    if path.leading_colon.is_some() {
        out.insert(0, "::".into())
    }
    out
}

fn has_item_tokens(tokens: proc_macro_tokens::TokenStream) -> bool {
    // A standard expression macro can contain a block with item declarations.
    // Never call such a payload inert merely because the callee is standard.
    tokens.into_iter().any(|token| match token {
        proc_macro_tokens::TokenTree::Ident(name) => {
            ["impl", "macro_rules", "use", "mod", "trait"].contains(&name.to_string().as_str())
        }
        proc_macro_tokens::TokenTree::Group(group) => has_item_tokens(group.stream()),
        proc_macro_tokens::TokenTree::Punct(p) => p.as_char() == '#',
        _ => false,
    })
}

pub(super) fn template_macros(
    tokens: proc_macro_tokens::TokenStream,
) -> Result<Vec<syn::Macro>, String> {
    use proc_macro_tokens::TokenTree;
    let tokens = tokens.into_iter().collect::<Vec<_>>();
    let mut out = Vec::new();
    let mut local_names = BTreeSet::new();
    let mut at = 0;
    while at < tokens.len() {
        if matches!(&tokens[at],TokenTree::Punct(p) if p.as_char()=='!')
            && matches!(tokens.get(at + 1), Some(TokenTree::Group(_)))
        {
            return Err("dynamic or unclassified parenthesized macro callee".into());
        }
        if let TokenTree::Group(group) = &tokens[at] {
            out.extend(template_macros(group.stream())?);
            at += 1;
            continue;
        }
        if matches!(&tokens[at],TokenTree::Punct(p) if p.as_char()=='$')
            && matches!(tokens.get(at+2),Some(TokenTree::Punct(p)) if p.as_char()=='!')
        {
            return Err("dynamic macro callee is not closed".into());
        }
        if let TokenTree::Ident(name) = &tokens[at] {
            if name == "macro_rules" {
                let (
                    Some(TokenTree::Punct(bang)),
                    Some(TokenTree::Ident(local)),
                    Some(TokenTree::Group(body)),
                ) = (tokens.get(at + 1), tokens.get(at + 2), tokens.get(at + 3))
                else {
                    return Err("unclosed nested macro definition".into());
                };
                if bang.as_char() != '!' {
                    return Err("invalid nested macro declaration".into());
                }
                local_names.insert(local.to_string());
                out.extend(template_macros(body.stream())?);
                at += 4;
                continue;
            }
            let start = at;
            let mut end = at + 1;
            while matches!(tokens.get(end),Some(TokenTree::Punct(p)) if p.as_char()==':')
                && matches!(tokens.get(end+1),Some(TokenTree::Punct(p)) if p.as_char()==':')
                && matches!(tokens.get(end + 2), Some(TokenTree::Ident(_)))
            {
                end += 3
            }
            if matches!(tokens.get(end),Some(TokenTree::Punct(p)) if p.as_char()=='!') {
                if matches!(tokens.get(end+1),Some(TokenTree::Punct(p)) if p.as_char()=='=') {
                    at = end + 2;
                    continue;
                }
                let Some(TokenTree::Group(group)) = tokens.get(end + 1) else {
                    if ["if", "while", "return", "break"].contains(&name.to_string().as_str()) {
                        at = end + 1;
                        continue;
                    }
                    return Err(format!(
                        "unclosed macro invocation after {name}: {}",
                        tokens[start..tokens.len().min(end + 5)]
                            .iter()
                            .cloned()
                            .collect::<proc_macro_tokens::TokenStream>()
                    ));
                };
                let call = tokens[start..end + 2]
                    .iter()
                    .cloned()
                    .collect::<proc_macro_tokens::TokenStream>();
                let mac = syn::parse2::<syn::Macro>(call)
                    .map_err(|e| format!("unreviewed macro binding: {e}"))?;
                out.push(mac);
                out.extend(template_macros(group.stream())?);
                at = end + 2;
                continue;
            }
        }
        at += 1;
    }
    out.retain(|mac| {
        !(mac.path.segments.len() == 1
            && local_names.contains(&mac.path.segments[0].ident.to_string()))
    });
    Ok(out)
}

pub(super) fn has_sensitive_template_impl(
    tokens: proc_macro_tokens::TokenStream,
    graph: &Graph,
    module: &str,
) -> Result<bool, String> {
    use proc_macro_tokens::TokenTree;
    let tokens = tokens.into_iter().collect::<Vec<_>>();
    for (at, token) in tokens.iter().enumerate() {
        if let TokenTree::Group(group) = token
            && has_sensitive_template_impl(group.stream(), graph, module)?
        {
            return Ok(true);
        }
        if !matches!(token,TokenTree::Ident(name) if name=="impl") {
            continue;
        }
        let mut end = at + 1;
        if matches!(tokens.get(end),Some(TokenTree::Punct(p)) if p.as_char()=='<') {
            let mut depth = 0;
            while let Some(token) = tokens.get(end) {
                if let TokenTree::Punct(p) = token {
                    depth += i32::from(p.as_char() == '<');
                    depth -= i32::from(p.as_char() == '>');
                }
                end += 1;
                if depth == 0 {
                    break;
                }
            }
        }
        let start = end;
        while let Some(token) = tokens.get(end) {
            if matches!(token,TokenTree::Group(g) if g.delimiter()==proc_macro_tokens::Delimiter::Brace)
            {
                break;
            }
            if matches!(token,TokenTree::Ident(name) if name=="for") {
                let header = tokens[start..end]
                    .iter()
                    .cloned()
                    .collect::<proc_macro_tokens::TokenStream>();
                let path = syn::parse2::<syn::Path>(header)
                    .map_err(|_| "dynamic implementation trait in macro template")?;
                if path.segments.len()==1 && graph.modules[module].items.iter().any(|item|
                    matches!(item,Item::Trait(def) if def.ident==path.segments[0].ident && test_only(&def.attrs))) {
                    break
                }
                let target = graph.resolve(module, &names(&path), &mut BTreeSet::new())?;
                graph.record(
                    format!("binding.macro_trait.{module}.{}", path.to_token_stream()),
                    format!("{target:?}"),
                );
                let role = match target {
                    Target::Builtin(name) => name.rsplit("::").next().unwrap().to_owned(),
                    Target::External(package, path) if package == "serde" => {
                        path.last().cloned().ok_or("empty trait")?
                    }
                    Target::Definition(_) => String::new(),
                    _ => return Err("opaque macro implementation trait".into()),
                };
                if [
                    "Drop",
                    "Default",
                    "Serialize",
                    "Deserialize",
                    "Ord",
                    "Eq",
                    "PartialOrd",
                    "PartialEq",
                ]
                .contains(&role.as_str())
                {
                    return Ok(true);
                }
                break;
            }
            end += 1;
        }
    }
    Ok(false)
}

impl Graph {
    pub fn verify_predicate(&self, file: &Path, path: &str) -> Result<(), String> {
        let module = self.file_module(file)?;
        let parts = path.split("::").map(str::to_owned).collect::<Vec<_>>();
        if path == "is_legacy_claim_contract_version" {
            let target = self.resolve(&module, &parts, &mut BTreeSet::new())?;
            let Target::Definition(id) = &target else {
                return Err("legacy claim predicate binding".into());
            };
            if id.package != "oasis7_world_state"
                || id.module != ["events"]
                || id.name != path
                || id.file != Path::new("crates/oasis7_world_state/src/events.rs")
            {
                return Err("legacy claim predicate redirected".into());
            }
            self.record(
                format!("binding.predicate.{module}.{path}"),
                format!("{target:?}"),
            );
            return Ok(());
        }
        let (method, prefix) = parts.split_last().ok_or("empty skip predicate")?;
        let target = self.resolve(&module, prefix, &mut BTreeSet::new())?;
        let known = matches!((&target,method.as_str()),
            (Target::Builtin(name),"is_none") if name=="core::option::Option")
            || matches!((&target,method.as_str()),(Target::Builtin(name),"is_empty") if ["alloc::vec::Vec", "alloc::string::String", "alloc::collections::BTreeMap", "alloc::collections::BTreeSet"].contains(&name.as_str()));
        if !known {
            let Target::Definition(id) = &target else {
                return Err("unreviewed skip predicate binding".into());
            };
            if method != "is_empty"
                || id.package != "oasis7_wasm_abi"
                || !id.module.is_empty()
                || id.name != "ModuleSchemaDeclarations"
                || id.file != Path::new("crates/oasis7_wasm_abi/src/lib.rs")
            {
                return Err("custom skip predicate is not its reviewed implementation".into());
            }
        }
        self.record(
            format!("binding.predicate.{module}.{path}"),
            format!("{target:?}::{method}"),
        );
        Ok(())
    }

    pub fn verify_scalar_reference(&self, file: &Path, expr: &syn::Expr) -> Result<(), String> {
        let syn::Expr::Path(path) = expr else {
            return Ok(());
        };
        let parts = names(&path.path);
        let (constant, prefix) = parts.split_last().ok_or("empty scalar reference")?;
        let module = self.file_module(file)?;
        let actual = self.resolve(&module, prefix, &mut BTreeSet::new())?;
        if prefix.len() != 1
            || prelude(&prefix[0]).as_ref() != Some(&actual)
            || !["MIN", "MAX"].contains(&constant.as_str())
        {
            return Err("scalar default reference is not the original primitive constant".into());
        }
        self.record(
            format!("binding.scalar.{module}.{}", parts.join("::")),
            format!("{actual:?}::{constant}"),
        );
        Ok(())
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
            let actual = self.resolve(
                module,
                &["schemars".into(), "JsonSchema".into()],
                &mut BTreeSet::new(),
            )?;
            if actual != Target::External("schemars".into(), vec!["JsonSchema".into()]) {
                return Err("schema derive binding redirected".into());
            }
            self.record(
                format!("binding.derive.{module}.schema"),
                format!("{actual:?}"),
            );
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
                if ["Serialize", "Deserialize"].contains(&name.as_str()) {
                    let actual = self.resolve(module, &names(&path), &mut BTreeSet::new())?;
                    if actual != Target::External("serde".into(), vec![name.clone()])
                        && actual != Target::External("serde_derive".into(), vec![name.clone()])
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
                } else {
                    // Builtin derives are allowed only without a competing
                    // imported/local macro binding. Unknown qualified names do
                    // not become builtin because their final segment matches.
                    if path.segments.len() != 1 || path.leading_colon.is_some() {
                        return Err(format!("unreviewed qualified builtin derive {name}"));
                    }
                    let binding = {
                        let _query = self.recording(false);
                        self.lookup(module, &name, false, &mut BTreeSet::new())?
                    };
                    match binding {
                        Some(Target::Definition(id)) => {
                            let owner = module_key(&id.package, &id.module);
                            if self.modules[&owner].definitions[&id.name]
                                .iter()
                                .any(|definition| matches!(definition, Definition::Macro(..)))
                            {
                                return Err(format!("builtin derive macro shadowed: {name}"));
                            }
                        }
                        Some(Target::External(..)) => {
                            return Err(format!("opaque builtin derive namespace: {name}"));
                        }
                        _ => {}
                    }
                    self.record(
                        format!("binding.derive.{module}.{name}"),
                        format!("compiler builtin {name}"),
                    );
                }
            }
        }
        Ok(())
    }

    pub fn verify_function(&self, file: &Path, name: &str) -> Result<(), String> {
        let module = self.file_module(file)?;
        let actual = self.resolve(
            &module,
            &name.split("::").map(str::to_owned).collect::<Vec<_>>(),
            &mut BTreeSet::new(),
        )?;
        let Target::Definition(id) = actual else {
            return Err("custom callback does not name its original function".into());
        };
        let declaration_module = if file
            == Path::new("crates/oasis7_world_state/src/events/domain_event.rs")
            && [
                "default_world_material_ledger",
                "default_module_action_fee_kind",
                "default_material_transit_priority",
                "default_logistics_route_available",
                "default_logistics_capacity_units",
            ]
            .contains(&name)
        {
            self.file_module(Path::new("crates/oasis7_world_state/src/events.rs"))?
        } else {
            module.clone()
        };
        let Some(Definition::Function(expected)) = self.modules[&declaration_module]
            .definitions
            .get(name)
            .and_then(|v| v.first())
        else {
            return Err("custom callback is not a same-source function".into());
        };
        if id != *expected {
            return Err("custom callback binding redirected".into());
        }
        let source = self.modules[&declaration_module]
            .items
            .iter()
            .find(|item| matches!(item, Item::Fn(function) if function.sig.ident == name))
            .ok_or("callback source body missing")?;
        // Constructor defaults also bind their real String/Vec/method scope;
        // an unchanged token body must not hide a redirected imported helper.
        self.pin_semantic_item(&id.file, source)?;
        self.record(
            format!("binding.callback.{module}.{name}"),
            format!(
                "{id:?} {}",
                self.modules[&declaration_module]
                    .items
                    .iter()
                    .find(|item| matches!(item, Item::Fn(function) if function.sig.ident == name))
                    .ok_or("callback source body missing")?
                    .to_token_stream()
            ),
        );
        Ok(())
    }

    pub fn audit_implementations(&self, closed: &BTreeSet<Identity>) -> Result<(), String> {
        // Every production scope is validated, but only a closed sensitive
        // implementation re-enables persistence of the actual binding route.
        let _recording = self.recording(false);
        for (key, module) in &self.modules {
            let mut audit = Audit {
                graph: self,
                module: key.clone(),
                closed,
                error: None,
                locals: Vec::new(),
                inside_function: 0,
            };
            for item in &module.items {
                audit.visit_item(item);
            }
            if let Some(error) = audit.error {
                return Err(error);
            }
        }
        Ok(())
    }

    pub(super) fn audit_macro(
        &self,
        module: &str,
        mac: &syn::Macro,
        seen: &mut BTreeSet<String>,
    ) -> Result<(), String> {
        self.audit_macro_attributes(module, mac.tokens.clone())?;
        let path = names(&mac.path);
        let rendered = mac.path.to_token_stream().to_string();
        let name = path.last().ok_or("empty macro")?;
        if path.len() == 1
            && self.modules[module].items.iter().any(|item| {
                matches!(item, Item::Macro(def) if def.ident.as_ref().is_some_and(|id| id == name)
                && test_only(&def.attrs))
            })
        {
            // Such a binding cannot expand in the production compilation.
            // Keep its cfg-bearing declaration in the explicit contract.
            let definition = self.modules[module].items.iter().find(|item|
                matches!(item, Item::Macro(def) if def.ident.as_ref().is_some_and(|id| id == name))).unwrap();
            self.record(
                format!("binding.test_macro.{module}.{name}"),
                definition.to_token_stream().to_string(),
            );
            return Ok(());
        }
        if STANDARD_MACROS.contains(&name.as_str())
            && (path.len() == 1 || path.first().is_some_and(|p| p == "std" || p == "core"))
        {
            if path.len() > 1
                && (path.len() != 2
                    || self.resolve(module, &path[..1], &mut BTreeSet::new())?
                        != Target::External(path[0].clone(), Vec::new()))
            {
                return Err("compiler macro namespace is shadowed".into());
            }
            if has_item_tokens(mac.tokens.clone()) {
                return Err("item-bearing expression macro needs an explicit contract".into());
            }
            if path.len() == 1 {
                match self.lookup(module, name, false, &mut BTreeSet::new())? {
                    Some(Target::Definition(id)) => {
                        let owner = module_key(&id.package, &id.module);
                        if self.modules[&owner].definitions[&id.name]
                            .iter()
                            .any(|definition| matches!(definition, Definition::Macro(..)))
                        {
                            return Err(format!("standard macro shadowed: {module}::{name}"));
                        }
                    }
                    Some(Target::External(_, _)) => {
                        return Err(format!("opaque standard macro binding: {module}::{name}"));
                    }
                    _ => {}
                }
            }
            for nested in template_macros(mac.tokens.clone())? {
                self.audit_macro(module, &nested, seen)?;
            }
            return Ok(());
        }
        let target = self.resolve(module, &path, &mut BTreeSet::new())?;
        if target == Target::External("serde_json".into(), vec!["json".into()])
            || target == Target::External("schemars".into(), vec!["json_schema".into()])
        {
            if has_item_tokens(mac.tokens.clone()) {
                return Err("item-bearing JSON expression macro".into());
            }
            self.record(
                format!("binding.macro.serde_json.{module}"),
                "serde_json::json expression contract".into(),
            );
            for nested in template_macros(mac.tokens.clone())? {
                self.audit_macro(module, &nested, seen)?;
            }
            return Ok(());
        }
        let Target::Definition(id) = target else {
            return Err(format!("unreviewed opaque macro {rendered}"));
        };
        let owner = module_key(&id.package, &id.module);
        let Some(Definition::Macro(_, definition)) = self.modules[&owner]
            .definitions
            .get(&id.name)
            .and_then(|v| v.first())
        else {
            return Err(format!(
                "macro binding is not a reviewed definition {rendered}"
            ));
        };
        let visit = format!("{id:?}");
        if !seen.insert(visit.clone()) {
            return Err("cyclic macro implementation binding".into());
        }
        if self.audit_existing_macro_adapter(module, &owner, &id, definition, mac, seen)? {
            return Ok(());
        }
        self.audit_macro_attributes(&owner, definition.mac.tokens.clone())
            .map_err(|e| format!("{e} in invoked macro {}", id.name))?;
        if has_sensitive_template_impl(definition.mac.tokens.clone(), self, &owner)? {
            return Err(format!(
                "sensitive implementation macro needs an explicit typed adapter: {}",
                id.name
            ));
        }
        if has_sensitive_template_impl(mac.tokens.clone(), self, module)? {
            return Err(
                "sensitive implementation in macro invocation requires an explicit adapter".into(),
            );
        }
        for nested in template_macros(definition.mac.tokens.clone())
            .map_err(|e| format!("{e} in macro {}", id.name))?
        {
            self.audit_macro(&owner, &nested, seen)?;
        }
        for nested in template_macros(mac.tokens.clone())? {
            self.audit_macro(module, &nested, seen)?;
        }
        // The complete template and invocation binding are independently
        // reviewed semantic nodes. Inspection prints their fingerprints;
        // ordinary regeneration cannot silently accept a new expansion.
        self.record(
            format!("binding.macro.definition.{owner}.{}", id.name),
            definition.to_token_stream().to_string(),
        );
        self.record(
            format!(
                "binding.macro.call.{module}.{}",
                blake3::hash(mac.to_token_stream().to_string().as_bytes()).to_hex()
            ),
            format!("{id:?} {}", mac.to_token_stream()),
        );
        seen.remove(&visit);
        Ok(())
    }
}

#[derive(Clone)]
enum Local {
    Own,
    Alias(Type),
    Import(Vec<String>),
    Macro(syn::ItemMacro),
    Glob(Vec<String>),
}

struct Audit<'a> {
    graph: &'a Graph,
    module: String,
    closed: &'a BTreeSet<Identity>,
    error: Option<String>,
    locals: Vec<BTreeMap<String, Local>>,
    inside_function: usize,
}

impl Audit<'_> {
    fn attributes(&self, attrs: &[syn::Attribute]) -> Result<(), String> {
        for attribute in attrs {
            let path = attribute.path();
            if ![
                "doc",
                "allow",
                "warn",
                "deny",
                "forbid",
                "expect",
                "cfg",
                "cfg_attr",
                "derive",
                "serde",
                "default",
                "repr",
                "inline",
                "path",
                "macro_export",
            ]
            .iter()
            .any(|name| path.is_ident(name))
            {
                return Err(format!(
                    "opaque production attribute in {}: {}",
                    self.module,
                    path.to_token_stream()
                ));
            }
            if path.is_ident("derive") {
                let paths = attribute
                    .parse_args_with(
                        syn::punctuated::Punctuated::<syn::Path, syn::Token![,]>::parse_terminated,
                    )
                    .map_err(|e| e.to_string())?;
                for path in paths {
                    let name = path
                        .segments
                        .first()
                        .ok_or("empty derive")?
                        .ident
                        .to_string();
                    if self.locals.iter().rev().any(|scope| {
                        matches!(scope.get(&name), Some(Local::Import(_) | Local::Macro(_)))
                    }) {
                        return Err(
                            "local procedural derive binding needs an explicit adapter".into()
                        );
                    }
                }
            }
        }
        self.graph.verify_module_derives(&self.module, attrs)
    }
    fn resolve_path(&self, path: &syn::Path) -> Result<Option<Target>, String> {
        let parts = names(path);
        for scope in self.locals.iter().rev() {
            if let Some(binding) = scope.get(parts.first().ok_or("empty local path")?) {
                return match binding {
                    Local::Import(prefix) => {
                        let mut target = prefix.clone();
                        target.extend_from_slice(&parts[1..]);
                        self.graph
                            .resolve(&self.module, &target, &mut BTreeSet::new())
                            .map(Some)
                    }
                    Local::Own => Ok(None),
                    _ => Err("unsupported local trait alias".into()),
                };
            }
            if scope
                .values()
                .any(|binding| matches!(binding, Local::Glob(_)))
            {
                return Err("implementation under local glob needs an explicit binding".into());
            }
        }
        self.graph
            .resolve(&self.module, &parts, &mut BTreeSet::new())
            .map(Some)
    }
    fn macro_call(&self, mac: &syn::Macro) -> Result<(), String> {
        let first = mac
            .path
            .segments
            .first()
            .ok_or("empty macro path")?
            .ident
            .to_string();
        for scope in self.locals.iter().rev() {
            if mac.path.segments.len() == 1 && matches!(scope.get(&first), Some(Local::Macro(_))) {
                break;
            }
            if let Some(Local::Import(prefix)) = scope.get(&first) {
                let mut path = prefix.clone();
                path.extend(
                    mac.path
                        .segments
                        .iter()
                        .skip(1)
                        .map(|segment| segment.ident.to_string()),
                );
                let mut resolved = mac.clone();
                resolved.path = syn::parse_str(&path.join("::")).map_err(|e| e.to_string())?;
                return self
                    .graph
                    .audit_macro(&self.module, &resolved, &mut BTreeSet::new());
            }
        }
        if mac.path.segments.len() == 1 {
            let name = mac.path.segments[0].ident.to_string();
            for scope in self.locals.iter().rev() {
                if let Some(Local::Macro(definition)) = scope.get(&name) {
                    self.graph
                        .audit_macro_attributes(&self.module, definition.mac.tokens.clone())
                        .map_err(|e| format!("{e} in invoked local macro {name}"))?;
                    self.graph
                        .audit_macro_attributes(&self.module, mac.tokens.clone())?;
                    if has_sensitive_template_impl(
                        definition.mac.tokens.clone(),
                        self.graph,
                        &self.module,
                    )? || has_item_tokens(mac.tokens.clone())
                    {
                        return Err(format!(
                            "local implementation macro requires adapter: {name}"
                        ));
                    }
                    for nested in template_macros(definition.mac.tokens.clone())?
                        .into_iter()
                        .chain(template_macros(mac.tokens.clone())?)
                    {
                        self.graph
                            .audit_macro(&self.module, &nested, &mut BTreeSet::new())?;
                    }
                    self.graph.record(
                        format!(
                            "binding.local_macro.{}.{}",
                            self.module,
                            blake3::hash(definition.to_token_stream().to_string().as_bytes())
                                .to_hex()
                        ),
                        format!("{} {}", definition.to_token_stream(), mac.to_token_stream()),
                    );
                    return Ok(());
                }
                for binding in scope.values() {
                    if let Local::Glob(prefix) = binding {
                        let target =
                            self.graph
                                .resolve(&self.module, prefix, &mut BTreeSet::new())?;
                        if let Some(actual) =
                            self.graph
                                .member(target, &name, false, &mut BTreeSet::new())?
                        {
                            match actual {
                                Target::Definition(id) => {
                                    let owner = module_key(&id.package, &id.module);
                                    if self.graph.modules[&owner].definitions[&id.name].iter().any(
                                        |definition| matches!(definition, Definition::Macro(..)),
                                    ) {
                                        let mut resolved = mac.clone();
                                        let mut path = prefix.clone();
                                        path.push(name.clone());
                                        resolved.path = syn::parse_str(&path.join("::"))
                                            .map_err(|e| e.to_string())?;
                                        return self.graph.audit_macro(
                                            &self.module,
                                            &resolved,
                                            &mut BTreeSet::new(),
                                        );
                                    }
                                }
                                _ => return Err("opaque local glob macro namespace".into()),
                            }
                        }
                    }
                }
            }
        }
        self.graph
            .audit_macro(&self.module, mac, &mut BTreeSet::new())
    }
    fn fail(&mut self, error: String) {
        if self.error.is_none() {
            self.error = Some(error)
        }
    }

    fn self_target(
        &self,
        ty: &Type,
        seen: &mut BTreeSet<String>,
    ) -> Result<Option<Target>, String> {
        let path = match ty {
            Type::Path(path) => path,
            Type::Array(_)
            | Type::Slice(_)
            | Type::Tuple(_)
            | Type::Reference(_)
            | Type::Ptr(_)
            | Type::BareFn(_)
            | Type::Never(_) => return Ok(None),
            Type::Paren(ty) => return self.self_target(&ty.elem, seen),
            Type::Group(ty) => return self.self_target(&ty.elem, seen),
            _ => return Err("unclosed implementation Self type".into()),
        };
        if path.qself.is_some() {
            return Err("associated implementation Self type".into());
        }
        if path.path.segments.len() == 1 {
            let name = path.path.segments[0].ident.to_string();
            for locals in self.locals.iter().rev() {
                if let Some(binding) = locals.get(&name) {
                    if !seen.insert(name.clone()) {
                        return Err("cyclic local Self alias".into());
                    }
                    return match binding {
                        Local::Own => Ok(None),
                        Local::Alias(ty) => self.self_target(ty, seen),
                        Local::Import(path) => self
                            .graph
                            .resolve(&self.module, path, &mut BTreeSet::new())
                            .map(Some),
                        Local::Macro(_) => Err("macro used as implementation type".into()),
                        Local::Glob(_) => Err("glob used as implementation type".into()),
                    };
                }
                if locals
                    .values()
                    .any(|binding| matches!(binding, Local::Glob(_)))
                {
                    return Err("implementation Self under local glob is not closed".into());
                }
            }
        }
        self.graph
            .type_head(&self.module, ty, &mut BTreeSet::new())
            .map(Some)
    }

    fn implementation(&mut self, item: &syn::ItemImpl) -> Result<(), String> {
        if test_only(&item.attrs) {
            return Ok(());
        }

        if item.trait_.is_none() && !self.graph.has_effect_method(item) {
            let name = match &*item.self_ty {
                Type::Path(path) => path.path.segments.last().map(|part| part.ident.to_string()),
                _ => None,
            };
            if !name.is_some_and(|name| self.closed.iter().any(|id| id.name == name)) {
                return Ok(());
            }
        }
        let mut generic = BTreeMap::new();
        for p in &item.generics.params {
            if let syn::GenericParam::Type(p) = p {
                generic.insert(p.ident.to_string(), Local::Own);
            }
        }
        self.locals.push(generic);
        let target = self.self_target(&item.self_ty, &mut BTreeSet::new());
        self.locals.pop();
        let target = target
            .map_err(|e| format!("{e}: {} in {}", item.self_ty.to_token_stream(), self.module))?;
        let Some(Target::Definition(id)) = target else {
            // A blanket implementation can compete with a reviewed custom
            // method even when its Self is a generic parameter. Pin the full
            // candidate rather than assuming that concrete Self is required.
            if self.graph.has_effect_method(item)
                && (Graph::blanket_self(item)
                    || matches!(target, Some(Target::Builtin(_) | Target::External(_, _))))
            {
                let _recording = self.graph.recording(true);
                if let Some((_, trait_path, _)) = &item.trait_
                    && !self.graph.pin_method_trait(&self.module, trait_path)?
                {
                    return Ok(());
                }
                self.graph.record(
                    format!(
                        "binding.generic_method_candidate.{}.{}",
                        self.module,
                        blake3::hash(item.to_token_stream().to_string().as_bytes())
                    ),
                    item.to_token_stream().to_string(),
                );
            }
            return Ok(());
        };
        if !self.closed.contains(&id) {
            return Ok(());
        }
        let _recording = self.graph.recording(true);
        self.self_target(&item.self_ty, &mut BTreeSet::new())?;
        let Some((_, trait_path, _)) = &item.trait_ else {
            self.graph.pin_called_methods(&self.module, item)?;
            self.graph.record(
                format!("binding.inherent.{}", self.module),
                format!("{id:?} {}", item.to_token_stream()),
            );
            return Ok(());
        };
        self.graph.record(
            format!("binding.closed_trait_impl.{}", self.module),
            format!("{id:?} {}", item.to_token_stream()),
        );
        let Some(actual) = self.resolve_path(trait_path)? else {
            return Ok(());
        };
        let role = match &actual {
            Target::Builtin(path) => path.rsplit("::").next().unwrap().to_owned(),
            Target::External(package, path) if package == "serde" && path.len() <= 2 => {
                path.last().cloned().ok_or("empty serde trait")?
            }
            Target::External(package, path) if package == "schemars" && path == &["JsonSchema"] => {
                "JsonSchema".into()
            }
            Target::Definition(_) => return Ok(()), // a different, local trait
            _ => {
                return Err(format!(
                    "opaque trait implementation on closed type {}: {actual:?}",
                    id.name
                ));
            }
        };
        let sensitive = [
            "Drop",
            "Default",
            "Serialize",
            "Deserialize",
            "Ord",
            "Eq",
            "PartialOrd",
            "PartialEq",
        ];
        if sensitive.contains(&role.as_str()) {
            if item
                .attrs
                .iter()
                .any(|a| a.path().is_ident("cfg") || a.path().is_ident("cfg_attr"))
            {
                return Err(format!(
                    "conditional sensitive implementation {}.{role}",
                    id.name
                ));
            }
            let allowed = match role.as_str() {
                "Serialize" | "Deserialize" | "PartialEq" => {
                    self.graph.reviewed_semantic_impl(&self.module, item)
                }
                // The generator separately admits every *invoked* default
                // through default_type(). Other existing manual defaults do
                // not execute while reading, but pin them so a later change
                // still requires explicit review.
                "Default" => true,
                _ => false,
            };
            if !allowed {
                return Err(format!(
                    "unreviewed actual implementation {}.{role}",
                    id.name
                ));
            }
            self.graph.record(
                format!("binding.impl.{}.{}.{role}", id.package, id.name),
                format!("{id:?} {actual:?} {}", item.to_token_stream()),
            );
        }
        Ok(())
    }
}

impl<'ast> Visit<'ast> for Audit<'_> {
    fn visit_attribute(&mut self, attribute: &'ast syn::Attribute) {
        if let Err(error) = self.attributes(std::slice::from_ref(attribute)) {
            self.fail(error)
        }
    }
    fn visit_item(&mut self, item: &'ast Item) {
        if self.error.is_some() || inactive(item) {
            return;
        }
        let attrs = match item {
            Item::Struct(i) => &i.attrs,
            Item::Enum(i) => &i.attrs,
            Item::Type(i) => &i.attrs,
            Item::Trait(i) => &i.attrs,
            Item::Fn(i) => &i.attrs,
            Item::Impl(i) => &i.attrs,
            Item::Use(i) => &i.attrs,
            Item::Mod(i) => &i.attrs,
            Item::Macro(i) => &i.attrs,
            Item::Const(i) => &i.attrs,
            Item::Static(i) => &i.attrs,
            Item::Union(i) => &i.attrs,
            Item::ForeignMod(i) => &i.attrs,
            Item::TraitAlias(i) => &i.attrs,
            _ => {
                self.fail("unsupported production item expansion".into());
                return;
            }
        };
        if let Err(error) = self.attributes(attrs) {
            self.fail(error);
            return;
        }
        visit::visit_item(self, item);
    }
    fn visit_item_mod(&mut self, item: &'ast syn::ItemMod) {
        // Production module items are visited once through their own actual
        // module scope. A module declared inside a function is not guessed.
        if self.inside_function > 0 || !self.locals.is_empty() {
            self.fail(format!(
                "local module requires a closed scope contract: {}",
                item.ident
            ));
        }
    }
    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        if test_only(&item.attrs) {
            return;
        }
        self.inside_function += 1;
        visit::visit_item_fn(self, item);
        self.inside_function -= 1;
    }
    fn visit_impl_item_fn(&mut self, item: &'ast syn::ImplItemFn) {
        if test_only(&item.attrs) {
            return;
        }
        if let Err(error) = self.attributes(&item.attrs) {
            self.fail(error);
            return;
        }
        self.inside_function += 1;
        visit::visit_impl_item_fn(self, item);
        self.inside_function -= 1;
    }
    fn visit_block(&mut self, block: &'ast syn::Block) {
        let mut locals = BTreeMap::new();
        for statement in &block.stmts {
            let syn::Stmt::Item(item) = statement else {
                continue;
            };
            if inactive(item) {
                continue;
            }
            match item {
                Item::Struct(i) => {
                    locals.insert(i.ident.to_string(), Local::Own);
                }
                Item::Enum(i) => {
                    locals.insert(i.ident.to_string(), Local::Own);
                }
                Item::Type(i) => {
                    locals.insert(i.ident.to_string(), Local::Alias((*i.ty).clone()));
                }
                Item::Use(i) => {
                    let mut bindings = Vec::new();
                    if let Err(error) = flatten_use(
                        &i.tree,
                        Vec::new(),
                        &i.vis,
                        &i.to_token_stream().to_string(),
                        &mut bindings,
                    ) {
                        self.fail(error);
                        return;
                    }
                    for binding in bindings {
                        match binding.name {
                            Some(name) => {
                                locals.insert(name, Local::Import(binding.path));
                            }
                            None => {
                                locals.insert(
                                    format!("*{}", locals.len()),
                                    Local::Glob(binding.path),
                                );
                            }
                        }
                    }
                }
                Item::Macro(i) if i.ident.is_some() => {
                    locals.insert(
                        i.ident.as_ref().unwrap().to_string(),
                        Local::Macro(i.clone()),
                    );
                }
                _ => {}
            }
        }
        self.locals.push(locals);
        visit::visit_block(self, block);
        self.locals.pop();
    }
    fn visit_item_impl(&mut self, item: &'ast syn::ItemImpl) {
        if let Err(error) = self.implementation(item) {
            self.fail(error);
            return;
        }
        visit::visit_item_impl(self, item);
    }
    fn visit_item_macro(&mut self, item: &'ast syn::ItemMacro) {
        if item.ident.is_some() {
            return;
        }
        if let Err(error) = self.macro_call(&item.mac) {
            self.fail(error)
        }
    }
    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        if let Err(error) = self.macro_call(mac) {
            self.fail(error)
        }
    }
}
