use super::*;
use crate::world_rules::{OrganizationDepositDelta, WorldRuleReceiptV1};

/// Borrowed latest rows only. The caller retains the backing reservation for
/// each sorted index until the canonical state writer has finished.
#[derive(Debug)]
pub struct TickRuleDebits<'a> {
    pub recovery: crate::world_rules::TickSupplyChanges<'a>,
    pub enabled: BTreeMap<&'a str, &'a OrganizationRegistrationV1>,
    pub members: BTreeMap<&'a str, MembershipEdits<'a>>,
    pub contracts: BTreeMap<&'a str, TickActivityContracts<'a>>,
    pub cases: BTreeMap<&'a str, crate::world_rules::OrganizationContinuityCaseV1>,
    pub assets: BTreeMap<&'a str, &'a crate::world_rules::OrganizationManifestAssetV1>,
    pub consumed: BTreeMap<&'a str, &'a str>,
    pub governance: BTreeMap<&'a str, &'a str>,
    pub intervals: BTreeMap<&'a str, Vec<&'a Delta>>,
    pub power: &'a BTreeMap<String, i64>,
    pub receipts: BTreeMap<&'a str, &'a WorldRuleReceiptV1>,
    pub deposits:
        BTreeMap<&'a str, std::borrow::Cow<'a, crate::world_rules::OrganizationEstateDepositV1>>,
    pub manifests: BTreeMap<&'a str, &'a OrganizationDepositDelta>,
}
impl TickRuleDebits<'_> {
    // Like OrganizationEffect::write, a first admitted industrial or supply
    // receipt creates rules on a legacy parent. Membership or settlement
    // alone must not synthesize a missing organization.
    pub(in super::super) fn initializes_rules(&self) -> bool {
        let changes = &self.recovery;
        !self.enabled.is_empty()
            || (!self.receipts.is_empty()
                && (!changes.roots.is_empty()
                    || !changes.lots.is_empty()
                    || !changes.manufacturing.is_empty()
                    || !changes.substitutes.is_empty()
                    || !changes.minimum.is_empty()
                    || changes.emergency.is_some()))
    }

    pub fn is_empty(&self) -> bool {
        self.recovery.orders.is_empty() && self.rules_empty()
    }

    pub(in super::super) fn rules_empty(&self) -> bool {
        // System Observe and Close can replace emergency supply without
        // producing a request receipt or any other rule edit.
        self.recovery.emergency.is_none()
            && self.recovery.claims.is_empty()
            && self.members.is_empty()
            && self.enabled.is_empty()
            && self.contracts.is_empty()
            && self.cases.is_empty()
            && self.assets.is_empty()
            && self.consumed.is_empty()
            && self.governance.is_empty()
            && self.intervals.is_empty()
            && self.power.is_empty()
            && self.receipts.is_empty()
            && self.deposits.is_empty()
            && self.manifests.is_empty()
    }
}
pub(crate) struct Overlay<'a, V, T>(
    pub &'a BTreeMap<String, V>,
    pub Option<&'a BTreeMap<&'a str, T>>,
);
impl<V: Serialize, T: Serialize> Serialize for Overlay<'_, V, T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let Some(rows) = self.1.filter(|r| !r.is_empty()) else {
            return self.0.serialize(serializer);
        };
        let mut count = self.0.len();
        visit_sorted(
            self.0.keys().map(|id| (id.as_str(), ())),
            rows.keys().map(|&id| (id, ())),
            |_, base, _| {
                count += usize::from(base.is_none());
                Ok::<_, S::Error>(())
            },
        )?;
        let mut map = serializer.serialize_map(Some(count))?;
        visit_sorted(
            self.0.iter().map(|(id, v)| (id.as_str(), v)),
            rows.iter().map(|(&id, v)| (id, v)),
            |id, old, new| {
                if let Some(v) = new {
                    map.serialize_entry(id, v)
                } else {
                    map.serialize_entry(id, old.expect("ordered merge always emits a row"))
                }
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

#[derive(Debug, Default)]
pub struct TickActivityContracts<'a> {
    pub sources: BTreeMap<&'a str, &'a crate::world_rules::OrganizationActivityContractSourceV1>,
    pub start: Option<u64>,
    pub pause: Option<&'a str>,
}

pub(super) struct HistoryEdits<'a>(
    pub(super) &'a OrganizationMembershipHistoryV1,
    pub(super) &'a TickRuleDebits<'a>,
);
impl Serialize for HistoryEdits<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let count = self.0.len()
            + self
                .1
                .members
                .keys()
                .filter(|id| !self.0.contains_key(**id))
                .count();
        let mut map = serializer.serialize_map(Some(count))?;
        visit_sorted(
            self.0.iter().map(|(id, v)| (id.as_str(), v)),
            self.1.members.iter().map(|(&id, v)| (id, v)),
            |id, old, new| match new {
                Some(members) => map.serialize_entry(id, &NewMembers(old, members)),
                None => map.serialize_entry(id, old.expect("retained organization")),
            },
        )?;
        map.end()
    }
}
type MembershipEdits<'a> = BTreeMap<&'a str, &'a IntervalRecord>;
type IntervalRecord = (u64, Option<u64>, String);
struct NewMembers<'a>(
    Option<&'a BTreeMap<String, Vec<IntervalRecord>>>,
    &'a MembershipEdits<'a>,
);
impl Serialize for NewMembers<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let count = self.0.map_or(0, BTreeMap::len)
            + self
                .1
                .keys()
                .filter(|id| self.0.is_none_or(|base| !base.contains_key(**id)))
                .count();
        let mut map = serializer.serialize_map(Some(count))?;
        visit_sorted(
            self.0
                .into_iter()
                .flat_map(|base| base.iter().map(|(id, v)| (id.as_str(), v))),
            self.1.iter().map(|(&id, &v)| (id, v)),
            |id, old, new| map.serialize_entry(id, &Append(old.map_or(&[], Vec::as_slice), new)),
        )?;
        map.end()
    }
}
struct Append<'a>(&'a [IntervalRecord], Option<&'a IntervalRecord>);
impl Serialize for Append<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;
        let mut seq =
            serializer.serialize_seq(Some(self.0.len() + usize::from(self.1.is_some())))?;
        for item in self.0.iter().chain(self.1) {
            seq.serialize_element(item)?;
        }
        seq.end()
    }
}

#[test]
fn emergency_observation_without_a_receipt_projects_only_over_existing_rules() {
    use crate::state::{WorldState, WorldStateProjection};
    use oasis7_agent_api::world_action::EmergencyObservationV1;

    let mut base = WorldState {
        world_rules: Some(WorldRulesStateV1::default()),
        ..Default::default()
    };
    let mut expected = base.clone();
    let supply = &mut expected.world_rules.as_mut().unwrap().emergency_supply;
    supply.observations.insert(
        "observation:region".into(),
        EmergencyObservationV1 {
            window_start: 1440,
            world_root: "private-prefix".into(),
            obligation_ids: ["minimum".into()].into(),
            normal_coverage: [("minimum".into(), 41)].into(),
        },
    );
    let power = BTreeMap::new();
    let mut edits = TickRuleDebits {
        recovery: Default::default(),
        enabled: Default::default(),
        members: Default::default(),
        contracts: Default::default(),
        cases: Default::default(),
        governance: Default::default(),
        assets: Default::default(),
        consumed: Default::default(),
        intervals: Default::default(),
        power: &power,
        receipts: Default::default(),
        deposits: Default::default(),
        manifests: Default::default(),
    };
    assert!(edits.is_empty());
    edits.recovery.emergency = Some(&expected.world_rules.as_ref().unwrap().emergency_supply);
    assert!(!edits.is_empty());
    let project = |state: &WorldState| {
        serde_json::to_vec(&WorldStateProjection::borrowed(state).with_tick_rule_debits(&edits))
    };
    assert_eq!(
        project(&base).unwrap(),
        serde_json::to_vec(&expected).unwrap()
    );
    base.world_rules = None;
    assert!(
        project(&base)
            .unwrap_err()
            .to_string()
            .contains("missing Tick organization rules")
    );
}
