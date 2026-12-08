//! Narrow standard-derived Debug qualification using the existing namespace audit.
use super::*;
impl Graph {
    pub fn qualify_bounded_debug(
        &self,
        file: &Path,
        name: &str,
        attrs: &[syn::Attribute],
    ) -> Result<Identity, String> {
        self.verify_derives(file, attrs)?;
        let mut debug = false;
        for attr in attrs.iter().filter(|attr| attr.path().is_ident("derive")) {
            let derives = attr
                .parse_args_with(
                    syn::punctuated::Punctuated::<syn::Path, syn::Token![,]>::parse_terminated,
                )
                .map_err(|e| e.to_string())?;
            debug |= derives.iter().any(|path| path.is_ident("Debug"));
        }
        if !debug {
            return Err(format!(
                "bounded Debug requires builtin derive(Debug): {name}"
            ));
        }
        let id = self.definition(file, name)?;
        self.bounded_debug_types.borrow_mut().insert(id.clone());
        Ok(id)
    }
}
