//! Borrow complete effective interval histories and sparse controller binding edits.
use super::tick_material_replay::visit_sorted;
#[path = "tick_rule_debits.rs"]
mod debits;
use crate::world_rules::OrganizationDepositDelta;
use crate::world_rules::{
    OrganizationActivityReceiptV1, OrganizationContinuityStateV1, OrganizationControllerBindingV1,
    OrganizationMembershipHistoryV1, OrganizationRegistrationV1, WorldRulesContinuityProjection,
    WorldRulesStateV1,
};
pub(crate) use debits::Overlay;
pub use debits::{TickActivityContracts, TickRuleDebits};
use serde::{
    Serialize, Serializer,
    ser::{SerializeMap, SerializeStruct},
};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, Serialize)]
pub struct TickMembershipInterval<'a>(pub u64, pub Option<u64>, pub &'a str);

#[derive(Debug, Clone, Copy)]
pub enum TickMembershipBinding<'a> {
    Retain,
    Replace(&'a OrganizationControllerBindingV1),
    Remove,
}

#[derive(Debug)]
pub struct TickMembershipMember<'a> {
    pub member_id: &'a str,
    pub intervals: &'a [TickMembershipInterval<'a>],
    pub binding: TickMembershipBinding<'a>,
}

#[derive(Debug)]
pub struct TickOrganizationMembershipRow<'a> {
    pub organization_id: &'a str,
    pub members: &'a [TickMembershipMember<'a>],
}

/// One original activity receipt or integrity pause selected for an organization.
#[derive(Debug)]
pub struct TickOrganizationSettlement<'a> {
    pub organization_id: &'a str,
    pub receipt: Option<(&'a str, &'a OrganizationActivityReceiptV1)>,
    pub paused_reason: Option<&'a str>,
}

impl<'a> TickOrganizationSettlement<'a> {
    pub fn key(&self) -> (&'a str, Option<&'a str>) {
        (self.organization_id, self.receipt.map(|(key, _)| key))
    }
}

pub(super) fn project_tick_rules<'a>(
    base: &'a WorldRulesStateV1,
    debits: Option<&'a TickRuleDebits<'a>>,
    membership: Option<&'a TickOrganizationMembership<'a>>,
    settlements: &'a [TickOrganizationSettlement<'a>],
) -> impl Serialize + 'a {
    Rules {
        debits,
        base,
        edits: membership.map_or(&[][..], |membership| membership.edits),
        settlements,
    }
}

/// Latest edits in strictly sorted organization and member order.
#[derive(Debug)]
pub struct TickOrganizationMembership<'a> {
    edits: &'a [TickOrganizationMembershipRow<'a>],
}

impl<'a> TickOrganizationMembership<'a> {
    pub fn new(edits: &'a [TickOrganizationMembershipRow<'a>]) -> Self {
        Self { edits }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.edits.is_empty()
    }

    pub fn project<'state>(
        &'state self,
        base: &'state WorldRulesStateV1,
    ) -> impl Serialize + 'state + use<'state> {
        Rules {
            debits: None,
            base,
            edits: self.edits,
            settlements: &[],
        }
    }
}

struct Rules<'a> {
    debits: Option<&'a TickRuleDebits<'a>>,
    base: &'a WorldRulesStateV1,
    edits: &'a [TickOrganizationMembershipRow<'a>],
    settlements: &'a [TickOrganizationSettlement<'a>],
}

impl Serialize for Rules<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let base = &self.base.organization_continuity;
        let ordered = self
            .edits
            .windows(2)
            .all(|pair| pair[0].organization_id < pair[1].organization_id);
        if !ordered
            || self.edits.iter().any(|row| {
                row.members.is_empty()
                    || !base.registrations.contains_key(row.organization_id)
                    || !row
                        .members
                        .windows(2)
                        .all(|pair| pair[0].member_id < pair[1].member_id)
            })
        {
            return Err(serde::ser::Error::custom(
                "invalid Tick organization membership rows",
            ));
        }
        if !self
            .settlements
            .windows(2)
            .all(|pair| pair[0].key() < pair[1].key())
            || self.settlements.iter().any(|row| {
                (!base.registrations.contains_key(row.organization_id)
                    && !self
                        .debits
                        .is_some_and(|d| d.enabled.contains_key(row.organization_id)))
                    || row.paused_reason.is_some() == row.receipt.is_some()
            })
        {
            return Err(serde::ser::Error::custom(
                "invalid Tick organization continuity rows",
            ));
        }
        let rules = WorldRulesContinuityProjection {
            base: self.base,
            organization_continuity: &Continuity {
                debits: self.debits,
                base,
                edits: self.edits,
                settlements: self.settlements,
            },
        };
        if let Some(edits) = self.debits {
            rules.serialize_fields(
                serializer,
                &power::Supply {
                    base: edits
                        .recovery
                        .emergency
                        .unwrap_or(&self.base.emergency_supply),
                    edits: edits.power,
                    registration: &edits.recovery,
                },
                &Overlay(&self.base.requests, Some(&edits.receipts)),
                &Overlay(&self.base.organization_estate, Some(&edits.deposits)),
                &Overlay(&self.base.governance_effects, Some(&edits.governance)),
                Some(&edits.recovery),
            )
        } else {
            rules.serialize(serializer)
        }
    }
}

#[derive(Serialize)]
#[serde(rename = "OrganizationContinuityStateV1")]
struct ContinuityFields<'a> {
    registrations: Registrations<'a>,
    availability: debits::Histories<'a>,
    activity_receipts: ActivityReceipts<'a>,
    membership_history: Histories<'a>,
    assets: Overlay<
        'a,
        crate::world_rules::OrganizationManifestAssetV1,
        &'a crate::world_rules::OrganizationManifestAssetV1,
    >,
    cases: Overlay<
        'a,
        crate::world_rules::OrganizationContinuityCaseV1,
        crate::world_rules::OrganizationContinuityCaseV1,
    >,
    consumed_effects: Overlay<'a, String, &'a str>,
}

struct Continuity<'a> {
    debits: Option<&'a TickRuleDebits<'a>>,
    base: &'a OrganizationContinuityStateV1,
    edits: &'a [TickOrganizationMembershipRow<'a>],
    settlements: &'a [TickOrganizationSettlement<'a>],
}

impl Serialize for Continuity<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let OrganizationContinuityStateV1 {
            registrations,
            availability,
            activity_receipts,
            membership_history,
            assets,
            cases,
            consumed_effects,
        } = self.base;
        ContinuityFields {
            registrations: Registrations {
                debits: self.debits,
                base: registrations,
                edits: self.edits,
                settlements: self.settlements,
            },
            availability: debits::Histories {
                base: availability,
                debits: self.debits,
            },
            activity_receipts: ActivityReceipts {
                base: activity_receipts,
                settlements: self.settlements,
            },
            membership_history: Histories {
                debits: self.debits,
                base: membership_history,
                edits: self.edits,
            },
            assets: Overlay(assets, self.debits.map(|r| &r.assets)),
            cases: Overlay(cases, self.debits.map(|r| &r.cases)),
            consumed_effects: Overlay(consumed_effects, self.debits.map(|r| &r.consumed)),
        }
        .serialize(serializer)
    }
}

struct ActivityReceipts<'a> {
    base: &'a BTreeMap<String, BTreeMap<String, OrganizationActivityReceiptV1>>,
    settlements: &'a [TickOrganizationSettlement<'a>],
}

impl Serialize for ActivityReceipts<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let changed = self
            .settlements
            .chunk_by(|a, b| a.organization_id == b.organization_id)
            .filter(|rows| rows.last().is_some_and(|row| row.receipt.is_some()));
        let new = changed
            .clone()
            .filter(|rows| !self.base.contains_key(rows[0].organization_id))
            .count();
        let mut output = serializer.serialize_map(Some(self.base.len() + new))?;
        let empty = BTreeMap::new();
        visit_sorted(
            self.base.iter().map(|(key, row)| (key.as_str(), row)),
            changed.map(|rows| (rows[0].organization_id, rows)),
            |key, base, changed| {
                if let Some(rows) = changed {
                    output.serialize_entry(
                        key,
                        &ActivityReceiptRows {
                            base: base.unwrap_or(&empty),
                            rows,
                        },
                    )
                } else {
                    output.serialize_entry(key, base.expect("an existing receipt map"))
                }
            },
        )?;
        output.end()
    }
}

struct ActivityReceiptRows<'a> {
    base: &'a BTreeMap<String, OrganizationActivityReceiptV1>,
    rows: &'a [TickOrganizationSettlement<'a>],
}

impl Serialize for ActivityReceiptRows<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let receipts = self.rows.iter().filter_map(|row| row.receipt);
        let new = receipts
            .clone()
            .filter(|(key, _)| !self.base.contains_key(*key))
            .count();
        let mut output = serializer.serialize_map(Some(self.base.len() + new))?;
        visit_sorted(
            self.base.iter().map(|(key, row)| (key.as_str(), row)),
            receipts,
            |key, base, changed| {
                output.serialize_entry(key, changed.or(base).expect("a receipt row"))
            },
        )?;
        output.end()
    }
}

struct Registrations<'a> {
    debits: Option<&'a TickRuleDebits<'a>>,
    base: &'a BTreeMap<String, OrganizationRegistrationV1>,
    edits: &'a [TickOrganizationMembershipRow<'a>],
    settlements: &'a [TickOrganizationSettlement<'a>],
}

impl Serialize for Registrations<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let count = self.base.len() + self.debits.map_or(0, |d| d.enabled.len());
        let mut output = serializer.serialize_map(Some(count))?;
        let mut memberships = self.edits.iter().peekable();
        let mut sources = self
            .debits
            .into_iter()
            .flat_map(|r| r.contracts.iter())
            .peekable();
        let mut intervals = self
            .debits
            .into_iter()
            .flat_map(|r| r.intervals.iter())
            .peekable();
        let mut manifests = self
            .debits
            .into_iter()
            .flat_map(|r| r.manifests.iter())
            .peekable();
        let mut pauses = self
            .settlements
            .iter()
            .filter(|row| row.paused_reason.is_some())
            .peekable();
        visit_sorted(
            self.base.iter().map(|(key, row)| (key.as_str(), row)),
            self.debits
                .into_iter()
                .flat_map(|d| d.enabled.iter().map(|(&id, &row)| (id, row))),
            |key, base, enabled| {
                let row = base.xor(enabled).ok_or_else(|| {
                    serde::ser::Error::custom("duplicate organization registration")
                })?;
                let edits = memberships
                    .next_if(|e| e.organization_id == key)
                    .map(|e| e.members);
                let contracts = sources.next_if(|(id, _)| **id == key).map(|(_, c)| c);
                let pause = pauses
                    .next_if(|settlement| settlement.organization_id == key)
                    .and_then(|settlement| settlement.paused_reason);
                let deposit = manifests
                    .next_if(|(id, _)| **id == key)
                    .map(|(_, &delta)| delta);
                let interval = intervals
                    .next_if(|(id, _)| **id == key)
                    .and_then(|(_, v)| v.last().copied());
                if edits.is_some()
                    || pause.is_some()
                    || deposit.is_some()
                    || interval.is_some()
                    || contracts.is_some()
                {
                    output.serialize_entry(
                        key,
                        &Registration {
                            contracts,
                            interval,
                            deposit,
                            row,
                            edits: edits.unwrap_or_default(),
                            pause,
                        },
                    )
                } else {
                    output.serialize_entry(key, row)
                }
            },
        )?;
        if manifests.next().is_some()
            || intervals.next().is_some()
            || memberships.next().is_some()
            || sources.next().is_some()
        {
            return Err(serde::ser::Error::custom(
                "missing tick manifest registration",
            ));
        }
        output.end()
    }
}

struct Registration<'a> {
    contracts: Option<&'a TickActivityContracts<'a>>,
    interval: Option<&'a crate::world_rules::OrganizationAvailabilityDelta>,
    deposit: Option<&'a OrganizationDepositDelta>,
    row: &'a OrganizationRegistrationV1,
    edits: &'a [TickMembershipMember<'a>],
    pause: Option<&'a str>,
}

impl Serialize for Registration<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let OrganizationRegistrationV1 {
            organization_id,
            founder_id,
            policy_version,
            enabled_at_world_tick,
            last_accounted_world_tick,
            activity_evidence_complete_through_world_tick,
            activity_evidence_paused_reason,
            availability_paused_reason,
            world_binding,
            charter_hash,
            registration_receipt,
            manifest_root,
            manifest_asset_refs,
            designated_successors,
            neutral_maintainers,
            appointment_authorities,
            remedy_adjudicators,
            residual_share_bps,
            controller_bindings,
            membership_controller_bindings,
            activity_sources,
            activity_observation_started_at_world_tick,
            activity_close_cursor_world_tick,
            activity_close_hash,
            activity_last_closed_event_id,
            activity_last_closed_event_hash,
        } = self.row;
        let (last_accounted_world_tick, availability_paused_reason) = self.interval.map_or(
            (last_accounted_world_tick, availability_paused_reason),
            |row| {
                (
                    &row.change.last_accounted_world_tick,
                    &row.change.availability_paused_reason,
                )
            },
        );
        let (manifest_root, manifest_asset_refs) = self
            .deposit
            .map_or((manifest_root, manifest_asset_refs), |row| {
                (&row.manifest_root, &row.manifest_asset_refs)
            });
        let start = self.contracts.and_then(|c| c.start);
        let before = start.map(|tick| tick.saturating_sub(1));
        let activity_evidence_complete_through_world_tick = before
            .as_ref()
            .unwrap_or(activity_evidence_complete_through_world_tick);
        let mut output = serializer.serialize_struct("OrganizationRegistrationV1", 26)?;
        macro_rules! fields {
            ($($field:ident),+ $(,)?) => { $(output.serialize_field(stringify!($field), $field)?;)+ };
        }
        fields!(
            organization_id,
            founder_id,
            policy_version,
            enabled_at_world_tick,
            last_accounted_world_tick,
            activity_evidence_complete_through_world_tick,
        );
        output.serialize_field(
            "activity_evidence_paused_reason",
            &self
                .pause
                .or(self.contracts.and_then(|c| c.pause))
                .or(activity_evidence_paused_reason.as_deref()),
        )?;
        fields!(
            availability_paused_reason,
            world_binding,
            charter_hash,
            registration_receipt,
            manifest_root,
            manifest_asset_refs,
            designated_successors,
            neutral_maintainers,
            appointment_authorities,
            remedy_adjudicators,
            residual_share_bps,
            controller_bindings,
        );
        output.serialize_field(
            "membership_controller_bindings",
            &Bindings {
                base: membership_controller_bindings,
                edits: self.edits,
            },
        )?;
        output.serialize_field(
            "activity_sources",
            &Overlay(activity_sources, self.contracts.map(|c| &c.sources)),
        )?;
        if let Some(start) = start {
            output.serialize_field("activity_observation_started_at_world_tick", &Some(start))?;
            output.serialize_field("activity_close_cursor_world_tick", &start.saturating_sub(1))?;
            output.serialize_field("activity_close_hash", &None::<String>)?;
            output.serialize_field("activity_last_closed_event_id", &None::<u64>)?;
            output.serialize_field("activity_last_closed_event_hash", &None::<String>)?;
        } else {
            fields!(
                activity_observation_started_at_world_tick,
                activity_close_cursor_world_tick,
                activity_close_hash,
                activity_last_closed_event_id,
                activity_last_closed_event_hash
            );
        }
        output.end()
    }
}

struct Bindings<'a> {
    base: &'a BTreeMap<String, OrganizationControllerBindingV1>,
    edits: &'a [TickMembershipMember<'a>],
}

impl Serialize for Bindings<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut count = self.base.len();
        for edit in self.edits {
            match (edit.binding, self.base.contains_key(edit.member_id)) {
                (TickMembershipBinding::Remove, true) => count -= 1,
                (TickMembershipBinding::Replace(_), false) => count += 1,
                _ => {}
            }
        }
        let mut output = serializer.serialize_map(Some(count))?;
        visit_sorted(
            self.base.iter().map(|(key, row)| (key.as_str(), row)),
            self.edits.iter().map(|row| (row.member_id, row.binding)),
            |key, base, edit| {
                let effective = match edit.unwrap_or(TickMembershipBinding::Retain) {
                    TickMembershipBinding::Retain => base,
                    TickMembershipBinding::Replace(row) => Some(row),
                    TickMembershipBinding::Remove => None,
                };
                if let Some(row) = effective {
                    output.serialize_entry(key, row)?;
                }
                Ok(())
            },
        )?;
        output.end()
    }
}

struct Histories<'a> {
    debits: Option<&'a TickRuleDebits<'a>>,
    base: &'a OrganizationMembershipHistoryV1,
    edits: &'a [TickOrganizationMembershipRow<'a>],
}

impl Serialize for Histories<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if let Some(debits) = self.debits.filter(|d| !d.members.is_empty()) {
            if !self.edits.is_empty() {
                return Err(serde::ser::Error::custom("overlapping membership writers"));
            }
            return debits::HistoryEdits(self.base, debits).serialize(serializer);
        }
        let count = self.base.len()
            + self
                .edits
                .iter()
                .filter(|edit| !self.base.contains_key(edit.organization_id))
                .count();
        let mut output = serializer.serialize_map(Some(count))?;
        visit_sorted(
            self.base.iter().map(|(key, row)| (key.as_str(), row)),
            self.edits
                .iter()
                .map(|row| (row.organization_id, row.members)),
            |key, base, edits| {
                if let Some(edits) = edits {
                    output.serialize_entry(key, &Members { base, edits })
                } else {
                    output.serialize_entry(key, base.expect("retained membership map"))
                }
            },
        )?;
        output.end()
    }
}

type Intervals = Vec<(u64, Option<u64>, String)>;

struct Members<'a> {
    base: Option<&'a BTreeMap<String, Intervals>>,
    edits: &'a [TickMembershipMember<'a>],
}

impl Serialize for Members<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let count = self.base.map_or(0, BTreeMap::len)
            + self
                .edits
                .iter()
                .filter(|edit| {
                    self.base
                        .is_none_or(|base| !base.contains_key(edit.member_id))
                })
                .count();
        let mut output = serializer.serialize_map(Some(count))?;
        visit_sorted(
            self.base
                .into_iter()
                .flat_map(|base| base.iter().map(|(key, row)| (key.as_str(), row))),
            self.edits.iter().map(|row| (row.member_id, row.intervals)),
            |key, base, edit| {
                if let Some(edit) = edit {
                    output.serialize_entry(key, edit)
                } else {
                    output.serialize_entry(key, base.expect("retained member history"))
                }
            },
        )?;
        output.end()
    }
}

#[path = "tick_restricted_power.rs"]
mod power;

#[test]
fn settlement_can_pause_a_registration_enabled_in_the_same_tick() {
    let row: OrganizationRegistrationV1 = serde_json::from_value(serde_json::json!({
        "organization_id":"org","founder_id":"alice","enabled_at_world_tick":7,
        "charter_hash":"c","registration_receipt":"r","manifest_root":"m",
        "manifest_asset_refs":[],"designated_successors":[],"neutral_maintainers":[],
        "appointment_authorities":[],"remedy_adjudicators":[],"residual_share_bps":{}
    }))
    .unwrap();
    let base = WorldRulesStateV1::default();
    let settlements = [TickOrganizationSettlement {
        organization_id: "org",
        receipt: None,
        paused_reason: Some("paused"),
    }];
    assert!(serde_json::to_vec(&project_tick_rules(&base, None, None, &settlements)).is_err());
    let power = std::collections::BTreeMap::new();
    let edits = TickRuleDebits {
        recovery: Default::default(),
        enabled: [("org", &row)].into(),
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
    let mut expected = base.clone();
    let mut paused = row.clone();
    paused.activity_evidence_paused_reason = Some("paused".into());
    expected
        .organization_continuity
        .registrations
        .insert("org".into(), paused);
    assert_eq!(
        serde_json::to_vec(&project_tick_rules(&base, Some(&edits), None, &settlements)).unwrap(),
        serde_json::to_vec(&expected).unwrap()
    );
}
