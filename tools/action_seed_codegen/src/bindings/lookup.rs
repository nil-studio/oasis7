//! Namespace-aware lookup and context-independent hit/miss caching.
use super::*;

pub(super) type LookupKey = (String, String, bool, bool);
pub(super) type LookupRecords = Vec<(String, String)>;
pub(super) type LookupDeps = Vec<String>;
pub(super) type LookupHitValue = (Target, LookupRecords, LookupDeps);
pub(super) type LookupHitCache = BTreeMap<LookupKey, LookupHitValue>;
pub(super) type LookupMissDepsCache = BTreeMap<LookupKey, LookupDeps>;

fn seen_disjoint(seen: &BTreeSet<String>, deps: &[String]) -> bool {
    seen.is_empty() || !seen.iter().any(|active| deps.binary_search(active).is_ok())
}

impl Graph {
    pub(super) fn note_lookup_visit(&self, visit: &str) {
        if let Some(top) = self.lookup_dep_frames.borrow_mut().last_mut() {
            top.insert(visit.to_owned());
        }
    }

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
        let visit = format!("lookup:{key}:{name}:{export}:{qualifier}");
        self.note_lookup_visit(&visit);
        if seen.contains(&visit) {
            self.lookup_cycle_hits.set(self.lookup_cycle_hits.get() + 1);
            let hit_depth = self
                .lookup_depths
                .borrow()
                .get(&visit)
                .copied()
                .unwrap_or(0);
            self.min_cycle_depth
                .set(self.min_cycle_depth.get().min(hit_depth));
            return Ok(None);
        }
        let cache_key = (key.to_owned(), name.to_owned(), export, qualifier);
        if let Some(deps) = self.lookup_miss_deps.borrow().get(&cache_key).cloned()
            && seen_disjoint(seen, &deps)
        {
            if let Some(top) = self.lookup_dep_frames.borrow_mut().last_mut() {
                top.extend(deps);
            }
            return Ok(None);
        }
        if let Some((target, records, deps)) =
            self.lookup_hit_cache.borrow().get(&cache_key).cloned()
            && seen_disjoint(seen, &deps)
        {
            if let Some(top) = self.lookup_dep_frames.borrow_mut().last_mut() {
                top.extend(deps);
            }
            for (record_key, record_value) in records {
                self.store(record_key, record_value);
            }
            return Ok(Some(target));
        }
        let my_depth = self.lookup_depths.borrow().len() + 1;
        let outer_min = self.min_cycle_depth.replace(usize::MAX);
        self.lookup_depths
            .borrow_mut()
            .insert(visit.clone(), my_depth);
        self.lookup_dep_frames
            .borrow_mut()
            .push(BTreeSet::from([visit.clone()]));
        self.candidates.borrow_mut().push(BTreeMap::new());
        let outcome = {
            let _capture = self.recording(true);
            self.lookup_inner(key, name, export, seen, qualifier)
        };
        let records = self.candidates.borrow_mut().pop().unwrap();
        let my_deps_set = self.lookup_dep_frames.borrow_mut().pop().unwrap();
        if let Some(parent_deps) = self.lookup_dep_frames.borrow_mut().last_mut() {
            parent_deps.extend(my_deps_set.iter().cloned());
        }
        seen.remove(&visit);
        self.lookup_depths.borrow_mut().remove(&visit);
        let inner_min = self.min_cycle_depth.get();
        self.min_cycle_depth.set(outer_min.min(inner_min));
        let result = outcome?;
        let context_independent = inner_min >= my_depth;
        if let Some(target) = &result {
            let entries = records.into_iter().collect::<Vec<_>>();
            for (record_key, record_value) in &entries {
                self.store(record_key.clone(), record_value.clone());
            }
            if context_independent && !self.lookup_hit_cache.borrow().contains_key(&cache_key) {
                let deps = my_deps_set.into_iter().collect::<Vec<_>>();
                self.lookup_hit_cache
                    .borrow_mut()
                    .insert(cache_key, (target.clone(), entries, deps));
            }
        } else if context_independent && !self.lookup_miss_deps.borrow().contains_key(&cache_key) {
            let deps = my_deps_set.into_iter().collect::<Vec<_>>();
            self.lookup_miss_cache
                .borrow_mut()
                .insert(cache_key.clone());
            self.lookup_miss_deps.borrow_mut().insert(cache_key, deps);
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
