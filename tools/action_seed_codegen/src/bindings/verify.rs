//! Verify both existing WorldState and new Client API outlets against their actual owner bindings.
use super::*;

impl Graph {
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
        let ty = syn::parse_str::<Type>(generated).map_err(|e| e.to_string())?;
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
        let generated = syn::parse_str::<Type>(generated).map_err(|e| e.to_string())?;
        if self.type_identity(&original_key, original)? != self.type_identity(outlet, &generated)? {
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
}
