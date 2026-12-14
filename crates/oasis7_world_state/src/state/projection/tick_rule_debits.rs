use super::*;
use crate::world_rules::{OrganizationDepositDelta, WorldRuleReceiptV1};

/// Borrowed latest rows only. The caller retains the backing reservation for
/// each sorted index until the canonical state writer has finished.
#[derive(Debug)]
pub struct TickRuleDebits<'a> {
    pub power: &'a BTreeMap<String, i64>,
    pub receipts: BTreeMap<&'a str, &'a WorldRuleReceiptV1>,
    pub deposits: BTreeMap<&'a str, &'a OrganizationDepositDelta>,
    pub manifests: BTreeMap<&'a str, &'a OrganizationDepositDelta>,
}
impl TickRuleDebits<'_> {
    pub fn is_empty(&self) -> bool {
        self.power.is_empty()
            && self.receipts.is_empty()
            && self.deposits.is_empty()
            && self.manifests.is_empty()
    }
}
pub(super) struct Additions<'a, V, T> {
    pub(super) base: &'a BTreeMap<String, V>,
    pub(super) rows: Option<&'a BTreeMap<&'a str, &'a T>>,
    pub(super) select: fn(&T) -> &V,
}
impl<V: Serialize, T> Serialize for Additions<'_, V, T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let Some(rows) = self.rows else {
            return self.base.serialize(serializer);
        };
        let mut map = serializer.serialize_map(Some(self.base.len() + rows.len()))?;
        visit_sorted(
            self.base.iter().map(|(id, v)| (id.as_str(), v)),
            rows.iter().map(|(&id, &v)| (id, (self.select)(v))),
            |id, old, new| match (old, new) {
                (Some(v), None) | (None, Some(v)) => map.serialize_entry(id, v),
                _ => Err(serde::ser::Error::custom("duplicate tick rule key")),
            },
        )?;
        map.end()
    }
}
