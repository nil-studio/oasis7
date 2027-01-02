//! Read retained industrial evidence without retaining any unrelated history.
use super::*;
use crate::util::measure_json_with_work_v1 as measure;
use oasis7_agent_api::world_action::{
    IndustrialDispositionV1, IndustrialLotAuthorityV1, IndustrialLotV1, RootOperationV1,
};

pub(super) struct Source<'a> {
    base: Option<&'a WorkState>,
    lots: BTreeMap<&'a str, &'a IndustrialLotV1>,
    auth: BTreeMap<&'a str, &'a IndustrialLotAuthorityV1>,
    roots: BTreeMap<&'a str, &'a RootOperationV1>,
    _fee: Option<MemoryReservation>,
}
impl<'a> Source<'a> {
    pub(super) fn new(t: &Transition<'a>, meter: &mut Meter<'_>) -> Result<Self> {
        meter.scan(t.prior.len())?;
        let mut n = 0;
        for w in t.prior.iter().filter_map(|row| row.work.as_ref()) {
            n = checked_sum(&[
                n,
                w.lots.len(),
                w.roots.len(),
                w.imported_lot_authorities.len(),
            ])?;
        }
        let fee = meter.reserve(product(tree::<&str, &IndustrialLotV1>(n)?, 3)?)?;
        let mut s = Self {
            base: t.read.rules.map(|r| &r.industrial_work),
            lots: BTreeMap::new(),
            auth: BTreeMap::new(),
            roots: BTreeMap::new(),
            _fee: fee,
        };
        for work in t.prior.iter().filter_map(|row| row.work.as_ref()) {
            for (key, row) in &work.lots {
                meter.lookup(n, key.len())?;
                s.lots.insert(key, row);
            }
            for (key, row) in &work.imported_lot_authorities {
                meter.lookup(n, key.len())?;
                s.auth.insert(key, row);
            }
            for (key, row) in &work.roots {
                meter.lookup(n, key.len())?;
                s.roots.insert(key, row);
            }
        }
        Ok(s)
    }

    pub(super) fn prepare(
        &self,
        t: &Transition<'a>,
        key: &str,
        meter: &mut Meter<'_>,
    ) -> Result<(IndustrialPrefix<'a>, usize)> {
        let mut prefix = IndustrialPrefix::default();
        let mut extra = 0;
        match t.op {
            Op::ImportQualifiedLot { facts, .. } => {
                let (digest, _fee) = meter.hash_json(&(key, facts))?;
                let id = format!("lot:{digest}");
                let mut existing = Some(0u64);
                let mut visit =
                    |k: &str, l: &'a IndustrialLotV1, meter: &mut Meter<'_>| -> Result<()> {
                        let bytes = measure(l, meter.work)?;
                        meter.charge(8, checked_sum(&[bytes, k.len()])?)?;
                        prefix.lot_count += 1;
                        if k == id {
                            prefix.same_lot = Some(l);
                        }
                        if l.owner_id == t.input.actor
                            && l.material == facts.material
                            && l.unit == facts.unit
                        {
                            existing = existing.and_then(|sum| sum.checked_add(l.remaining));
                        }
                        prefix.repeated |= l.provenance_ref == facts.provenance_ref;
                        Ok(())
                    };
                if let Some(work) = self.base {
                    for (k, l) in &work.lots {
                        meter.lookup(self.lots.len(), k.len())?;
                        if !self.lots.contains_key(k.as_str()) {
                            visit(k, l, meter)?;
                        }
                    }
                }
                for (k, l) in &self.lots {
                    visit(k, l, meter)?;
                }
                prefix.existing = existing;
            }
            Op::ReleaseLot { lot_ref } => {
                let id = lot_ref.id.as_str();
                meter.lookup(self.lots.len(), id.len())?;
                meter.lookup(self.base.map_or(0, |w| w.lots.len()), id.len())?;
                prefix.same_lot = self
                    .lots
                    .get(id)
                    .copied()
                    .or_else(|| self.base?.lots.get(id));
                if let Some(l) = prefix.same_lot {
                    extra = measure(l, meter.work)?;
                }
                if let Some(a) = self.authority(id, meter)? {
                    extra = checked_sum(&[extra, measure(a, meter.work)?])?;
                }
                let retained = self
                    .base
                    .into_iter()
                    .flat_map(|w| w.roots.iter().map(|(k, v)| (k.as_str(), v, false)));
                let staged = self.roots.iter().map(|(k, v)| (*k, *v, true));
                for (k, root, updated) in retained.chain(staged) {
                    meter.lookup(self.roots.len(), k.len())?;
                    if !updated && self.roots.contains_key(k) {
                        continue;
                    }
                    let key = &root.root_ref.id;
                    meter.lookup(self.base.map_or(0, |w| w.dispositions.len()), key.len())?;
                    let mut disposition = self.base.and_then(|w| w.dispositions.get(key));
                    meter.scan(t.prior.len())?;
                    for w in t.prior.iter().filter_map(|r| r.work.as_ref()) {
                        meter.lookup(w.dispositions.len(), key.len())?;
                        disposition = w.dispositions.get(key).or(disposition);
                    }
                    if disposition
                        .is_some_and(|d| d.disposition == IndustrialDispositionV1::Terminate)
                    {
                        continue;
                    }
                    meter.scan(root.slots.len())?;
                    for slot in root.slots.values().filter(|s| !s.consumed) {
                        for parent in &slot.parents {
                            let bytes = measure(&parent.lot_ref, meter.work)?;
                            meter.charge(1, bytes)?;
                            prefix.bound |= parent.lot_ref == *lot_ref;
                        }
                    }
                }
            }
            Op::AcceptRoot {
                factory_id,
                recipe_id,
                batches,
                ..
            } => {
                let state = super::super::world(t.read);
                let (digest, _fee) = meter.hash_json(&(key, t.op))?;
                let id = format!("root:{digest}");
                let count = self.base.map_or(0, |w| w.roots.len());
                meter.lookup(count, id.len())?;
                meter.lookup(self.roots.len(), id.len())?;
                prefix.same_root = self
                    .roots
                    .get(id.as_str())
                    .copied()
                    .or_else(|| self.base?.roots.get(&id));
                prefix.root_count = count;
                for k in self.roots.keys() {
                    meter.lookup(count, k.len())?;
                    prefix.root_count +=
                        usize::from(!self.base.is_some_and(|w| w.roots.contains_key(*k)));
                }
                meter.lookup(state.retired_factory_ids.len(), factory_id.len())?;
                meter.lookup(state.recipe_profiles.len(), recipe_id.len())?;
                if let Some(factory) = &t.factory {
                    extra = measure(factory, meter.work)?;
                }
                prefix.stage = Some(t.stage);
                prefix.industry = Some(t.industry);
                meter.lookup(t.industry.recipes.len(), recipe_id.len())?;
                if let Some(p) = t
                    .industry
                    .recipes
                    .get(recipe_id)
                    .map(|r| &*r.0)
                    .or_else(|| state.recipe_profiles.get(recipe_id))
                {
                    extra = checked_sum(&[extra, measure(p, meter.work)?])?;
                }
                let _plan = meter.reserve(64 << 10)?;
                meter.charge(4096, checked_sum(&[64 << 10, recipe_id.len()])?)?;
                if let Some(plan) = crate::builtin_or_progression_recipe_plan(recipe_id, *batches) {
                    extra = checked_sum(&[extra, measure(&plan, meter.work)?])?;
                    for output in &plan.produce {
                        meter.lookup(state.product_profiles.len(), output.kind.len())?;
                        meter.lookup(t.industry.products.len(), output.kind.len())?;
                        if let Some(profile) = t
                            .industry
                            .products
                            .get(&output.kind)
                            .map(|r| &*r.0)
                            .or_else(|| state.product_profiles.get(&output.kind))
                        {
                            extra = checked_sum(&[
                                extra,
                                measure(profile, meter.work)?,
                                tree::<String, i64>(profile.maintenance_sink.len())?,
                            ])?;
                        }
                    }
                }
                prefix.digest = t.state_digest;
                prefix.request_digest = Some(t.request_digest);
            }
            _ => return Err(ControlPageError::Invalid("industrial escrow command").into()),
        }
        Ok((prefix, extra))
    }
    pub(super) fn authority(
        &self,
        id: &str,
        meter: &mut Meter<'_>,
    ) -> Result<Option<&'a IndustrialLotAuthorityV1>> {
        meter.lookup(self.auth.len(), id.len())?;
        meter.lookup(
            self.base.map_or(0, |w| w.imported_lot_authorities.len()),
            id.len(),
        )?;
        Ok(self
            .auth
            .get(id)
            .copied()
            .or_else(|| self.base?.imported_lot_authorities.get(id)))
    }
}
