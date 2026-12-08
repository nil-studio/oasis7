//! Original key-constructor lexical dependencies, using the common resolver.
use super::*;
impl Graph {
    pub fn pin_key_constructor(&self, file: &Path, name: &str) -> Result<Identity, String> {
        let id = self.definition(file, name)?;
        let module = self.file_module(file)?;
        let mut found = None;
        for item in &self.modules[&module].items {
            let Item::Impl(implementation) = item else {
                continue;
            };
            if implementation.trait_.is_some() || test_only(&implementation.attrs) {
                continue;
            }
            let target = self.type_head(&module, &implementation.self_ty, &mut BTreeSet::new())?;
            if target != Target::Definition(id.clone()) {
                continue;
            }
            if found.is_some() {
                return Err(format!("key constructor impl is no longer unique: {name}"));
            }
            found = Some(item);
        }
        let item = found.ok_or_else(|| format!("missing original key constructor: {name}"))?;
        self.pin_semantic_item(file, item)?;
        Ok(id)
    }
}
