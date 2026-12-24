//! Field semantics shared by every source-generated DATA root.
use super::*;

impl Model {
    pub(super) fn derived(d: &Decl, name: &str) -> bool {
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
    pub(super) fn default_type(&self, t: &Type) -> Result<(), String> {
        let Type::Path(t) = t else {
            return Err("unsupported default shape".into());
        };
        let n = t.path.segments.last().unwrap().ident.to_string();
        if self
            .aliases
            .get(&n)
            .is_some_and(|target| ["u64", "String"].contains(&target.as_str()))
        {
            return Ok(());
        }
        if [
            "Option", "Vec", "BTreeMap", "BTreeSet", "String", "bool", "u8", "u16", "u32", "u64",
            "u128", "usize", "i8", "i16", "i32", "i64", "f32", "f64",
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
    pub(super) fn order_type(&self, t: &Type) -> Result<(), String> {
        let Type::Path(t) = t else {
            return Err("unsupported ordered key shape".into());
        };
        let seg = t.path.segments.last().unwrap();
        let n = seg.ident.to_string();
        if [
            "String", "bool", "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64",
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
    pub(super) fn container_contracts(&self, t: &Type) -> Result<(), String> {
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
    pub(super) fn field(&self, p: &Path, f: &syn::Field, indent: usize) -> Result<String, String> {
        let a = site_attrs(&f.attrs, Site::Field)?;
        if a.flatten {
            return Err("flattened field requires its source-derived owner adapter".into());
        }
        if let Some(predicate) = &a.predicate {
            self.graph.verify_predicate(p, predicate)?;
        }
        self.container_contracts(&f.ty)?;
        if a.default == Some(None) {
            self.default_type(&f.ty)?;
        }
        let n = f
            .ident
            .as_ref()
            .ok_or("tuple field needs explicit adapter")?
            .to_string();
        let wire = a.rename.unwrap_or(n.clone());
        let ty = self.ty_at(p, &f.ty)?;
        let mode = if let Some(custom) = a.custom {
            self.graph.verify_function(p, &custom)?;
            if n == "signatures"
                && custom == "unique_signatures"
                && p.ends_with("governance_authorization.rs")
            {
                "unique_signatures".into()
            } else if n == "own_stop_intent"
                && custom == "required_stop_intent"
                && p == Path::new("crates/oasis7_agent_api/src/game/task_cleanup_v2.rs")
            {
                "required".into()
            } else {
                return Err(format!("unreviewed custom {custom}"));
            }
        } else if let Some(Some(fun)) = a.default.clone()
            && p == Path::new("crates/oasis7_agent_api/src/legacy_economy.rs")
        {
            if ty != "String" || fun != format!("default_{n}") {
                return Err("unreviewed lease quote text default".into());
            }
            let getter = self.graph.verify_lease_quote_text_default(p, &n)?;
            format!("text_default({getter}())")
        } else if let Some(Some(fun)) = a.default.clone()
            && p == Path::new("crates/oasis7_agent_api/src/provider.rs")
            && ["observation_schema_version", "action_schema_version"].contains(&n.as_str())
        {
            if ty != "String" || fun != format!("default_{n}") {
                return Err("unreviewed provider text default".into());
            }
            let getter = self.graph.verify_provider_text_default(p, &n)?;
            format!("text_default({getter}())")
        } else if let Some(Some(fun)) = a.default.clone() {
            self.graph.verify_function(p, &fun)?;
            let default_source =
                if p == Path::new("crates/oasis7_world_state_records/src/events/domain_event.rs") {
                    Path::new("crates/oasis7_world_state_records/src/events.rs")
                } else {
                    p
                };
            let e = self
                .defaults
                .get(&(default_source.to_owned(), fun.clone()))
                .ok_or_else(|| format!("unclosed scalar default {fun}"))?;
            let s = match e {
                syn::Expr::Lit(l) if matches!(l.lit, syn::Lit::Int(_) | syn::Lit::Bool(_)) => {
                    e.to_token_stream().to_string()
                }
                syn::Expr::Path(x)
                    if x.path.segments.len() == 2
                        && ["u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64"]
                            .contains(&x.path.segments[0].ident.to_string().as_str())
                        && ["MAX", "MIN"]
                            .contains(&x.path.segments[1].ident.to_string().as_str()) =>
                {
                    self.graph.verify_scalar_reference(default_source, e)?;
                    e.to_token_stream().to_string()
                }
                syn::Expr::Path(path) if path.path.segments.len() == 2 => {
                    let enum_name = path.path.segments[0].ident.to_string();
                    let variant = &path.path.segments[1].ident;
                    let Some((_, Decl::Enum(decl))) = self.types.get(&enum_name) else {
                        return Err(format!("default {fun} is not an enum literal"));
                    };
                    if !decl.variants.iter().any(|v| v.ident == *variant && matches!(v.fields, Fields::Unit)) {
                        return Err(format!("default {fun} is not an allocation-free enum variant"));
                    }
                    let original: Type = syn::parse_str(&enum_name).map_err(|e| e.to_string())?;
                    self.graph.verify_type(default_source, &original, &ty)?;
                    format!("{}::{variant}", self.name(&enum_name)?)
                }
                syn::Expr::Call(_) if p == Path::new("crates/oasis7_world_state_records/src/industry_records.rs")
                    && [("default_receipt_material_stack", "MaterialStack :: new (String :: new () , 0)"),
                        ("default_receipt_product_validation_decision", "ProductValidationDecision :: rejected (String :: new () , 0 , false , Vec :: new () , Vec :: new ())")]
                        .contains(&(fun.as_str(), e.to_token_stream().to_string().as_str())) => {
                    let syn::Expr::Call(call) = e else { unreachable!() };
                    let syn::Expr::Path(path) = &*call.func else { return Err("default constructor shape".into()) };
                    let owner = path.path.segments[0].ident.to_string();
                    let constructor = &path.path.segments[1].ident;
                    let original: Type = syn::parse_str(&owner).map_err(|e| e.to_string())?;
                    self.graph.verify_type(default_source, &original, &ty)?;
                    let args = call.args.to_token_stream();
                    format!("{}::{constructor}({args})", self.name(&owner)?)
                }
                syn::Expr::Call(call) if call.args.is_empty()
                    && e.to_token_stream().to_string() == "MaterialLedgerId :: world ()" => {
                    let original: Type = syn::parse_str("MaterialLedgerId").unwrap();
                    self.graph.verify_type(default_source, &original, &ty)?;
                    format!("{}::World", self.name("MaterialLedgerId")?)
                }
                _ => {
                    return Err(format!(
                        "default {fun} is not a pure supported scalar expression"
                    ));
                }
            };
            format!("scalar({s})")
        } else if a.default.is_some() || ty.starts_with("Option<") {
            // This recursively proves the original Default is derived from
            // allocation-free scalars, empty containers or a unit enum variant.
            self.default_type(&f.ty)?;
            "default".into()
        } else {
            "required".into()
        };
        let pad = " ".repeat(indent);
        let line = format!("{pad}{n}: ({wire:?}, {ty}, {mode}),\n");
        Ok(if line.len() <= 101 {
            line
        } else {
            format!("{pad}{n}: (\n{pad}    {wire:?},\n{pad}    {ty},\n{pad}    {mode}\n{pad}),\n")
        })
    }
}
