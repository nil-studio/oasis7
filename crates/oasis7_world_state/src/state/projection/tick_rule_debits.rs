use super::*;
use crate::world_rules::{OrganizationDepositDelta, WorldRuleReceiptV1};

/// Borrowed latest rows only. The caller retains the backing reservation for
/// each sorted index until the canonical state writer has finished.
#[derive(Debug)]
pub struct TickRuleDebits<'a> {
    pub intervals: BTreeMap<&'a str, Vec<&'a Delta>>,
    pub power: &'a BTreeMap<String, i64>,
    pub receipts: BTreeMap<&'a str, &'a WorldRuleReceiptV1>,
    pub deposits: BTreeMap<&'a str, &'a OrganizationDepositDelta>,
    pub manifests: BTreeMap<&'a str, &'a OrganizationDepositDelta>,
}
impl TickRuleDebits<'_> {
    pub fn is_empty(&self) -> bool {
        self.intervals.is_empty()
            && self.power.is_empty()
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

use crate::world_rules::{
    OrganizationAvailabilityDelta as Delta, OrganizationAvailabilityIntervalChange as Change,
    OrganizationAvailabilityIntervalV1 as Interval,
};
pub(super) struct Histories<'a> {
    pub base: &'a BTreeMap<String, Vec<Interval>>,
    pub debits: Option<&'a TickRuleDebits<'a>>,
}
impl Serialize for Histories<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let Some(debits) = self.debits.filter(|d| !d.intervals.is_empty()) else {
            return self.base.serialize(serializer);
        };
        let mut count = self.base.len();
        visit_sorted(
            self.base.keys().map(|id| (id.as_str(), ())),
            debits.intervals.keys().map(|&id| (id, ())),
            |_, base, _| {
                count += usize::from(base.is_none());
                Ok::<_, S::Error>(())
            },
        )?;
        let mut map = serializer.serialize_map(Some(count))?;
        visit_sorted(
            self.base.iter().map(|(id, v)| (id.as_str(), v)),
            debits.intervals.iter().map(|(&id, v)| (id, v)),
            |id, base, next| {
                map.serialize_entry(
                    id,
                    &History(
                        base.map_or(&[], Vec::as_slice),
                        next.map_or(&[], Vec::as_slice),
                    ),
                )
            },
        )?;
        map.end()
    }
}
struct History<'a>(&'a [Interval], &'a [&'a Delta]);
impl Serialize for History<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;
        let appended = self
            .1
            .iter()
            .filter(|d| matches!(d.change.interval, Change::Append(_)))
            .count();
        let mut seq = serializer.serialize_seq(Some(self.0.len() + appended))?;
        let mut pending = None;
        if let Some((last, head)) = self.0.split_last() {
            for row in head {
                seq.serialize_element(row)?;
            }
            pending = Some(Extended(last, last.through_world_tick));
        }
        for delta in self.1 {
            match &delta.change.interval {
                Change::Append(new) => {
                    if let Some(row) = pending.take() {
                        seq.serialize_element(&row)?;
                    }
                    pending = Some(Extended(new, new.through_world_tick));
                }
                Change::ExtendLast { through_world_tick } => {
                    let row = pending.as_mut().ok_or_else(|| {
                        serde::ser::Error::custom("missing availability interval")
                    })?;
                    row.1 = *through_world_tick;
                }
            }
        }
        if let Some(row) = pending {
            seq.serialize_element(&row)?;
        }
        seq.end()
    }
}
struct Extended<'a>(&'a Interval, u64);
impl Serialize for Extended<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let Interval {
            from_world_tick,
            through_world_tick: _,
            world_writes_available,
            notice_available,
            remedy_available,
            evidence_status,
            world_binding,
            registration_receipt,
            certificate_hash,
        } = self.0;
        let mut s = serializer.serialize_struct("OrganizationAvailabilityIntervalV1", 9)?;
        s.serialize_field("from_world_tick", from_world_tick)?;
        s.serialize_field("through_world_tick", &self.1)?;
        s.serialize_field("world_writes_available", world_writes_available)?;
        s.serialize_field("notice_available", notice_available)?;
        s.serialize_field("remedy_available", remedy_available)?;
        s.serialize_field("evidence_status", evidence_status)?;
        s.serialize_field("world_binding", world_binding)?;
        s.serialize_field("registration_receipt", registration_receipt)?;
        s.serialize_field("certificate_hash", certificate_hash)?;
        s.end()
    }
}
