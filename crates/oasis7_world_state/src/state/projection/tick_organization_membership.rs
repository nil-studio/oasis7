//! Borrow complete effective interval histories and sparse controller binding edits.
use super::tick_material_replay::visit_sorted;
use crate::world_rules::{
    OrganizationContinuityStateV1, OrganizationControllerBindingV1,
    OrganizationMembershipHistoryV1, OrganizationRegistrationV1, WorldRulesContinuityProjection,
    WorldRulesStateV1,
};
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

/// Latest edits in strictly sorted organization and member order.
#[derive(Debug)]
pub struct TickOrganizationMembership<'a> {
    edits: &'a [TickOrganizationMembershipRow<'a>],
}

impl<'a> TickOrganizationMembership<'a> {
    pub fn new(edits: &'a [TickOrganizationMembershipRow<'a>]) -> Self {
        Self { edits }
    }

    pub fn project<'state>(
        &'state self,
        base: &'state WorldRulesStateV1,
    ) -> impl Serialize + 'state + use<'state> {
        Rules {
            base,
            edits: self.edits,
        }
    }
}

struct Rules<'a> {
    base: &'a WorldRulesStateV1,
    edits: &'a [TickOrganizationMembershipRow<'a>],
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
        WorldRulesContinuityProjection {
            base: self.base,
            organization_continuity: &Continuity {
                base,
                edits: self.edits,
            },
        }
        .serialize(serializer)
    }
}

#[derive(Serialize)]
#[serde(rename = "OrganizationContinuityStateV1")]
struct ContinuityFields<'a> {
    registrations: Registrations<'a>,
    availability: &'a BTreeMap<String, Vec<crate::world_rules::OrganizationAvailabilityIntervalV1>>,
    activity_receipts:
        &'a BTreeMap<String, BTreeMap<String, crate::world_rules::OrganizationActivityReceiptV1>>,
    membership_history: Histories<'a>,
    assets: &'a BTreeMap<String, crate::world_rules::OrganizationManifestAssetV1>,
    cases: &'a BTreeMap<String, crate::world_rules::OrganizationContinuityCaseV1>,
    consumed_effects: &'a BTreeMap<String, String>,
}

struct Continuity<'a> {
    base: &'a OrganizationContinuityStateV1,
    edits: &'a [TickOrganizationMembershipRow<'a>],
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
                base: registrations,
                edits: self.edits,
            },
            availability,
            activity_receipts,
            membership_history: Histories {
                base: membership_history,
                edits: self.edits,
            },
            assets,
            cases,
            consumed_effects,
        }
        .serialize(serializer)
    }
}

struct Registrations<'a> {
    base: &'a BTreeMap<String, OrganizationRegistrationV1>,
    edits: &'a [TickOrganizationMembershipRow<'a>],
}

impl Serialize for Registrations<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut output = serializer.serialize_map(Some(self.base.len()))?;
        visit_sorted(
            self.base.iter().map(|(key, row)| (key.as_str(), row)),
            self.edits
                .iter()
                .map(|edit| (edit.organization_id, edit.members)),
            |key, base, edits| {
                let row = base.ok_or_else(|| {
                    serde::ser::Error::custom("missing organization registration")
                })?;
                if let Some(edits) = edits {
                    output.serialize_entry(key, &Registration { row, edits })
                } else {
                    output.serialize_entry(key, row)
                }
            },
        )?;
        output.end()
    }
}

struct Registration<'a> {
    row: &'a OrganizationRegistrationV1,
    edits: &'a [TickMembershipMember<'a>],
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
        );
        output.serialize_field(
            "membership_controller_bindings",
            &Bindings {
                base: membership_controller_bindings,
                edits: self.edits,
            },
        )?;
        fields!(
            activity_sources,
            activity_observation_started_at_world_tick,
            activity_close_cursor_world_tick,
            activity_close_hash,
            activity_last_closed_event_id,
            activity_last_closed_event_hash,
        );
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
    base: &'a OrganizationMembershipHistoryV1,
    edits: &'a [TickOrganizationMembershipRow<'a>],
}

impl Serialize for Histories<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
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
