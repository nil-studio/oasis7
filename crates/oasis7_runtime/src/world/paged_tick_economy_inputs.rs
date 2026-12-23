//! Only the ABI-visible positive stacks are materialized. In particular,
//! the World compatibility balance is not an extra ledger before normalization.
use super::*;
use build_materials::{key_bytes, pay_ledger_lookup};
use oasis7_agent_api::MaterialStack;
use oasis7_proto::memory_budget::{ReservedValue, requested_btree_bytes};
pub(in super::super) type Inputs = BTreeMap<String, Vec<MaterialStack>>;
type Selection<'a> =
    BTreeMap<&'a MaterialLedgerId, (Option<&'a Balances>, Option<&'a AmountEdits>)>;
fn tree<K, V>(n: usize) -> Result<usize> {
    requested_btree_bytes::<K, V>(n).ok_or_else(invalid)
}

impl MaterialRows<'_> {
    pub(in super::super) fn economy_inputs<C: FnMut() -> bool>(
        &self,
        preferred: &MaterialLedgerId,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ReservedValue<(Vec<MaterialStack>, Inputs)>> {
        let (world, changes) = self.transit_projection(ctx)?;
        let count = add(add(self.base_ledgers.len(), changes.len())?, 1)?;
        let meta = tree::<&MaterialLedgerId, (Option<&Balances>, Option<&AmountEdits>)>(count)?;
        if meta > maximum {
            return Err(invalid());
        }
        let _meta = ctx.memory_budget().reserve(meta, MemoryClass::Ordinary)?;
        let mut selected = Selection::new();
        let world_id = MaterialLedgerId::World;
        for (id, row) in self.base_ledgers {
            pay_ledger_lookup(count, id, ctx)?;
            selected.insert(id, (Some(row), None));
        }
        if let Some(world) = world {
            pay_ledger_lookup(count, &world_id, ctx)?;
            selected.insert(&world_id, (Some(world), None));
        }
        for (id, row) in changes {
            pay_ledger_lookup(count, id, ctx)?;
            selected.entry(id).or_default().1 = Some(row);
        }
        let mut bytes = add(
            size_of::<(Vec<MaterialStack>, Inputs)>(),
            tree::<String, Vec<MaterialStack>>(count)?,
        )?;
        for (id, (base, edits)) in &selected {
            let length = add(32, key_bytes(id))?;
            ctx.charge_work(
                12 * 64,
                amount(mul(12 * 64, add(length, key_bytes(preferred))?)?)?,
            )?;
            bytes = add(bytes, mul(4, length)?)?;
            let cells = add(
                base.map_or(0, Balances::len),
                edits.map_or(0, AmountEdits::len),
            )?;
            bytes = add(bytes, mul(mul(2, cells)?, size_of::<MaterialStack>())?)?;
            for kind in base
                .iter()
                .flat_map(|m| m.keys())
                .chain(edits.iter().flat_map(|m| m.keys()))
            {
                ctx.charge_work(12 * 64, amount(mul(12 * 64, kind.len())?)?)?;
                bytes = add(bytes, mul(2, kind.len())?)?;
            }
        }
        if bytes > maximum {
            return Err(invalid());
        }
        ctx.charge_work(count as u64, bytes as u64)?;
        let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        let mut result = Inputs::new();
        let mut primary = Vec::new();
        for (id, (base, edits)) in selected {
            let capacity = add(
                base.map_or(0, Balances::len),
                edits.map_or(0, AmountEdits::len),
            )?;
            let mut stacks = Vec::with_capacity(capacity);
            if stacks.capacity() != capacity {
                return Err(invalid());
            }
            for (kind, value) in base.into_iter().flatten() {
                if *value > 0 && !edits.is_some_and(|m| m.contains_key(kind)) {
                    stacks.push(MaterialStack::new(kind.clone(), *value));
                }
            }
            for (kind, value) in edits.into_iter().flatten() {
                if let Some(amount) = value.value().filter(|n| *n > 0) {
                    stacks.push(MaterialStack::new(kind.clone(), amount));
                }
            }
            stacks.sort_unstable_by(|a, b| a.kind.cmp(&b.kind));
            if preferred == id {
                primary = stacks.clone();
            }
            result.insert(id.to_string(), stacks);
        }
        Ok(fee.retain((primary, result)))
    }
}
