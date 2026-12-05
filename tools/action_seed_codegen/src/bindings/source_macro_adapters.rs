//! Narrow adapters for existing source macros, with actual arguments closed.
use super::audit::{has_sensitive_template_impl, template_macros};
use super::*;

impl Graph {
    pub(super) fn audit_existing_macro_adapter(
        &self,
        module: &str,
        owner: &str,
        id: &Identity,
        definition: &syn::ItemMacro,
        mac: &syn::Macro,
        seen: &mut BTreeSet<String>,
    ) -> Result<bool, String> {
        let visit = format!("{id:?}");
        if id.package == "oasis7_client_api"
            && id.file
                == Path::new("crates/oasis7_client_api/src/world_service_correlation_trace_work.rs")
            && id.name == "scalar"
        {
            // This existing serializer emits named scalar methods, never
            // impls or wire declarations. Close its one repetition template
            // and audit the actual substituted identifiers and types.
            let expected: syn::ItemMacro = syn::parse_str("macro_rules! scalar { ($($name:ident:$t:ty),*) => { $(fn $name(self,_:$t)->Result<(),Error>{self.scalar(std::mem::size_of::<$t>() as u64)})* }; }").map_err(|e| e.to_string())?;
            if expected.mac.tokens.to_string() != definition.mac.tokens.to_string() {
                return Err("scalar serializer template changed".into());
            }
            use syn::parse::Parser;
            let pairs = (|input: syn::parse::ParseStream<'_>| {
                let mut pairs = Vec::new();
                while !input.is_empty() {
                    let name: syn::Ident = input.parse()?;
                    input.parse::<syn::Token![:]>()?;
                    let ty: Type = input.parse()?;
                    pairs.push((name, ty));
                    if input.is_empty() {
                        break;
                    }
                    input.parse::<syn::Token![,]>()?;
                }
                Ok(pairs)
            })
            .parse2(mac.tokens.clone())
            .map_err(|e| e.to_string())?;
            let mut expanded = proc_macro2::TokenStream::new();
            for (name, ty) in pairs {
                expanded.extend(quote::quote!(fn #name(self,_:#ty)->Result<(),Error>{self.scalar(std::mem::size_of::<#ty>() as u64)}));
            }
            self.audit_macro_attributes(&owner, expanded.clone())?;
            if has_sensitive_template_impl(expanded, self, &owner)? {
                return Err("scalar serializer emitted an implementation".into());
            }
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
            return Ok(true);
        }
        if id.package == "oasis7_client_api"
            && id.file
                == Path::new("crates/oasis7_client_api/src/world_service_correlation_trace_work.rs")
            && id.name == "compound"
        {
            let expected: syn::ItemMacro = syn::parse_str("macro_rules! compound { ($trait:ident,$method:ident) => { impl<A: CapabilityCanonicalWorkV1> $trait for Trace<'_, A> { type Ok = (); type Error = Error; fn $method<T: Serialize + ?Sized>(&mut self, v: &T) -> Result<(), Error> { v.serialize(Trace { source: self.source, metrics: self.metrics, }) } fn end(self) -> Result<(), Error> { self.scalar(0) } } }; }").map_err(|e| e.to_string())?;
            if expected.mac.tokens.to_string() != definition.mac.tokens.to_string() {
                return Err("compound serializer template changed".into());
            }
            use syn::parse::Parser;
            let (tr, method) = (|input: syn::parse::ParseStream<'_>| {
                let tr: syn::Ident = input.parse()?;
                input.parse::<syn::Token![,]>()?;
                let method: syn::Ident = input.parse()?;
                Ok((tr, method))
            })
            .parse2(mac.tokens.clone())
            .map_err(|e| e.to_string())?;
            let trait_target = self.resolve(&owner, &[tr.to_string()], &mut BTreeSet::new())?;
            if !matches!(&trait_target, Target::External(package, path)
                if package == "serde" && path.len() == 2 && path[0] == "ser"
                    && ["SerializeSeq", "SerializeTuple", "SerializeTupleStruct", "SerializeTupleVariant"].contains(&path[1].as_str()))
            {
                return Err("compound serializer trait redirected".into());
            }
            let expanded = quote::quote!(impl<A: CapabilityCanonicalWorkV1> #tr for Trace<'_, A> {
                type Ok = (); type Error = Error;
                fn #method<T: Serialize + ?Sized>(&mut self, v: &T) -> Result<(), Error> {
                    v.serialize(Trace { source: self.source, metrics: self.metrics, })
                }
                fn end(self) -> Result<(), Error> { self.scalar(0) }
            });
            let receiver = self.resolve(&owner, &["Trace".into()], &mut BTreeSet::new())?;
            let Target::Definition(receiver_id) = &receiver else {
                return Err("compound serializer receiver redirected".into());
            };
            if receiver_id.package != "oasis7_client_api"
                || receiver_id.name != "Trace"
                || receiver_id.file != id.file
                || self.effect_types.borrow().contains(receiver_id)
            {
                return Err("compound serializer receiver is a closed type".into());
            }
            // Exact template plus two parsed identifiers contain no unreviewed
            // attributes or items. These methods belong to this distinct Trace,
            // so an unrelated closed type's method named `end` is irrelevant.
            self.record(
                format!("binding.macro.receiver.{owner}"),
                format!("{receiver:?}"),
            );
            if has_sensitive_template_impl(expanded, self, &owner)? {
                return Err("compound serializer emitted a sensitive implementation".into());
            }
            self.record(
                format!("binding.macro.definition.{owner}.{}", id.name),
                definition.to_token_stream().to_string(),
            );
            self.record(
                format!(
                    "binding.macro.call.{module}.{}",
                    blake3::hash(mac.to_token_stream().to_string().as_bytes()).to_hex()
                ),
                format!("{id:?} {trait_target:?} {}", mac.to_token_stream()),
            );
            seen.remove(&visit);
            return Ok(true);
        }
        if id.package == "oasis7_client_api"
            && id.file
                == Path::new("crates/oasis7_client_api/src/world_service_correlation_trace_work.rs")
            && id.name == "fields"
        {
            let expected: syn::ItemMacro = syn::parse_str("macro_rules! fields { ($trait:ident) => { impl<A: CapabilityCanonicalWorkV1> $trait for Trace<'_, A> { type Ok = (); type Error = Error; fn serialize_field<T: Serialize + ?Sized>(&mut self, k: &'static str, v: &T,) -> Result<(), Error> { self.text(k)?; v.serialize(Trace { source: self.source, metrics: self.metrics, }) } fn end(self) -> Result<(), Error> { self.scalar(0) } } }; }").map_err(|e| e.to_string())?;
            if expected.mac.tokens.to_string() != definition.mac.tokens.to_string() {
                return Err("field serializer template changed".into());
            }
            let tr: syn::Ident = syn::parse2(mac.tokens.clone()).map_err(|e| e.to_string())?;
            let trait_target = self.resolve(&owner, &[tr.to_string()], &mut BTreeSet::new())?;
            if !matches!(&trait_target, Target::External(package, path)
                if package == "serde" && path.len() == 2 && path[0] == "ser"
                    && ["SerializeStruct", "SerializeStructVariant"].contains(&path[1].as_str()))
            {
                return Err("field serializer trait redirected".into());
            }
            let receiver = self.resolve(&owner, &["Trace".into()], &mut BTreeSet::new())?;
            let Target::Definition(receiver_id) = &receiver else {
                return Err("field serializer receiver redirected".into());
            };
            if receiver_id.package != "oasis7_client_api"
                || receiver_id.name != "Trace"
                || receiver_id.file != id.file
                || self.effect_types.borrow().contains(receiver_id)
            {
                return Err("field serializer receiver is a closed type".into());
            }
            self.record(
                format!("binding.macro.receiver.{owner}"),
                format!("{receiver:?}"),
            );
            self.record(
                format!("binding.macro.definition.{owner}.{}", id.name),
                definition.to_token_stream().to_string(),
            );
            self.record(
                format!(
                    "binding.macro.call.{module}.{}",
                    blake3::hash(mac.to_token_stream().to_string().as_bytes()).to_hex()
                ),
                format!("{id:?} {trait_target:?} {}", mac.to_token_stream()),
            );
            seen.remove(&visit);
            return Ok(true);
        }
        if id.package == "oasis7_formal_protocol"
            && id.file
                == Path::new(
                    "crates/oasis7_formal_protocol/src/controlled_authority/formal/business_index_paid.rs",
                )
            && id.name == "owner"
        {
            use proc_macro2::TokenTree;
            use syn::parse::Parser;
            let tokens = definition
                .mac
                .tokens
                .clone()
                .into_iter()
                .collect::<Vec<_>>();
            let [
                TokenTree::Group(matcher),
                TokenTree::Punct(eq),
                TokenTree::Punct(arrow),
                TokenTree::Group(body),
                TokenTree::Punct(semi),
            ] = tokens.as_slice()
            else {
                return Err("paid owner macro rule shape".into());
            };
            let expected: proc_macro2::TokenStream =
                "$name:ident, $method:ident, $ty:ty".parse().unwrap();
            if matcher.stream().to_string() != expected.to_string()
                || eq.as_char() != '='
                || arrow.as_char() != '>'
                || semi.as_char() != ';'
            {
                return Err("paid owner macro matcher changed".into());
            }
            let (name, method, ty) = (|input: syn::parse::ParseStream<'_>| {
                let name: syn::Ident = input.parse()?;
                input.parse::<syn::Token![,]>()?;
                let method: syn::Ident = input.parse()?;
                input.parse::<syn::Token![,]>()?;
                let ty: Type = input.parse()?;
                Ok((name, method, ty))
            })
            .parse2(mac.tokens.clone())
            .map_err(|e| e.to_string())?;
            fn substitute(
                tokens: proc_macro2::TokenStream,
                args: &BTreeMap<String, proc_macro2::TokenStream>,
            ) -> Result<proc_macro2::TokenStream, String> {
                let mut tokens = tokens.into_iter();
                let mut output = proc_macro2::TokenStream::new();
                while let Some(token) = tokens.next() {
                    match token {
                        TokenTree::Punct(p) if p.as_char() == '$' => {
                            let Some(TokenTree::Ident(name)) = tokens.next() else {
                                return Err("unsupported owner macro substitution".into());
                            };
                            output.extend(
                                args.get(&name.to_string())
                                    .ok_or("unbound owner macro parameter")?
                                    .clone(),
                            );
                        }
                        TokenTree::Group(group) => {
                            output.extend([TokenTree::Group(proc_macro2::Group::new(
                                group.delimiter(),
                                substitute(group.stream(), args)?,
                            ))]);
                        }
                        token => output.extend([token]),
                    }
                }
                Ok(output)
            }
            let args = BTreeMap::from([
                ("name".into(), name.to_token_stream()),
                ("method".into(), method.to_token_stream()),
                ("ty".into(), ty.to_token_stream()),
            ]);
            let expanded = substitute(body.stream(), &args)?;
            self.audit_macro_attributes(&owner, expanded.clone())?;
            if has_sensitive_template_impl(expanded.clone(), self, &owner)? {
                return Err("sensitive paid owner macro implementation".into());
            }
            for nested in template_macros(expanded)? {
                self.audit_macro(&owner, &nested, seen)?;
            }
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
            return Ok(true);
        }
        Ok(false)
    }
}
