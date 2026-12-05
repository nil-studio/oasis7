//! Namespace-aware lookup and context-independent miss caching.
use super::*;

impl Graph {
    pub(super) fn lookup(
        &self,
        key: &str,
        name: &str,
        export: bool,
        seen: &mut BTreeSet<String>,
    ) -> Result<Option<Target>, String> {
        self.lookup_namespace(key, name, export, seen, false)
    }

    pub(super) fn lookup_namespace(
        &self,
        key: &str,
        name: &str,
        export: bool,
        seen: &mut BTreeSet<String>,
        qualifier: bool,
    ) -> Result<Option<Target>, String> {
        let cache_key = (key.to_owned(), name.to_owned(), export, qualifier);
        if self.lookup_miss_cache.borrow().contains(&cache_key) {
            return Ok(None);
        }
        let cycles_before = self.lookup_cycle_hits.get();
        let result = self.candidate(|| self.lookup_inner(key, name, export, seen, qualifier))?;
        if result.is_none() && self.lookup_cycle_hits.get() == cycles_before {
            self.lookup_miss_cache.borrow_mut().insert(cache_key);
        }
        Ok(result)
    }

    pub(super) fn qualifier_target(&self, target: &Target) -> bool {
        match target {
            Target::Definition(id) => self.modules[&module_key(&id.package, &id.module)]
                .definitions
                .get(&id.name)
                .is_some_and(|definitions| {
                    definitions.iter().any(|d| {
                        matches!(
                            d,
                            Definition::Type(_) | Definition::Alias(_, _) | Definition::Trait(_)
                        )
                    })
                }),
            _ => true,
        }
    }
}
