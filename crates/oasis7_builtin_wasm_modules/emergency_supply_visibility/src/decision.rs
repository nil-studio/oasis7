//! Pure projection policy for EmergencySupplyStateV1::for_reader.
//! The authenticated host pins a reader and a paid snapshot for the entire
//! walk. Do not send rows, identities or world state to the module. Keys are
//! opaque per-walk exact equality classes within each namespace. None is
//! anonymous, never an empty or default identity. A failed lookup aborts;
//! only genuine absence is None. No result authorizes a world write.
//!
//! Build the complete visible need set from Need, Provider and Review.
//! Project existing needs by OUTER key, collecting embedded obligation IDs.
//! Union the reader's own service obligations before projecting services.
//! Keep both sets across pages. No partial result may escape on failure.
//! The host retains independent privacy enforcement and the original shape
//! of all other fields. A narrower public API still enforces its own ACL.
use serde::{Deserialize, Serialize};

type Key = u64;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Viewer {
    #[serde(deserialize_with = "Option::deserialize")]
    reader: Option<Key>,
}

impl Viewer {
    fn is(&self, party: Key) -> bool {
        self.reader == Some(party)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Field {
    Need,
    Service,
    EvidenceObligation,
    EvidenceCoverage,
    ObservationObligation,
    ObservationCoverage,
    IntervalCoverage,
    Requested,
    Demand,
    FrozenLedger,
    Allocation,
    Review,
}

#[derive(Clone, Copy, Deserialize, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Set {
    VisibleNeeds,
    Obligations,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Need { viewer: Viewer, outer: Key, beneficiary: Key },
    Provider { viewer: Viewer, provider: Key },
    Review { batch_id: Key },
    Batch {
        #[serde(deserialize_with = "Option::deserialize")]
        authorization_id: Option<Key>,
    },
    Reviewer {
        viewer: Viewer,
        #[serde(deserialize_with = "Option::deserialize")]
        reviewer: Option<Key>,
        need_id: Key,
    },
    Service { viewer: Viewer, beneficiary: Key, obligation: Key },
    Lookup { field: Field, key: Key },
    // Only after Lookup has selected the set and key. Need and Review
    // have dedicated continuations, all remaining fields use Entry.
    NeedEntry { visible: bool, obligation: Key },
    ReviewEntry { visible: bool, viewer: Viewer, requester: Key },
    Entry { member: bool },
    RestrictedPower { viewer: Viewer, beneficiary: Key },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    IncludeNeed { key: Key },
    IncludeAllRequested,
    ReadBatch { key: Key },
    ReadAuthorization { key: Key },
    IncludeObligation { key: Key },
    Skip,
    Contains { set: Set, key: Key },
    RetainAndIncludeObligation { key: Key },
    Retain,
    Remove,
}

pub fn decide(input: Input) -> Decision {
    use self::{Decision::*, Input as I, Set::*};
    match input {
        I::Need { viewer, outer, beneficiary } => {
            if viewer.is(beneficiary) { IncludeNeed { key: outer } } else { Skip }
        }
        I::Provider { viewer, provider } => {
            if viewer.is(provider) { IncludeAllRequested } else { Skip }
        }
        // Preserve the batch/authorization join even for an anonymous reader.
        I::Review { batch_id } => ReadBatch { key: batch_id },
        I::Batch { authorization_id: Some(key) } => ReadAuthorization { key },
        I::Batch { authorization_id: None } => Skip,
        I::Reviewer { viewer, reviewer: Some(party), need_id } if viewer.is(party) => {
            IncludeNeed { key: need_id }
        }
        I::Reviewer { .. } => Skip,
        I::Service { viewer, beneficiary, obligation } => {
            if viewer.is(beneficiary) { IncludeObligation { key: obligation } } else { Skip }
        }
        I::Lookup { field, key } => {
            let set = match field {
                Field::Need | Field::IntervalCoverage | Field::Requested | Field::Demand
                | Field::FrozenLedger | Field::Allocation | Field::Review => VisibleNeeds,
                Field::Service | Field::EvidenceObligation | Field::EvidenceCoverage
                | Field::ObservationObligation | Field::ObservationCoverage => Obligations,
            };
            Contains { set, key }
        }
        I::NeedEntry { visible: true, obligation } => {
            RetainAndIncludeObligation { key: obligation }
        }
        I::NeedEntry { visible: false, .. } => Remove,
        I::ReviewEntry { visible, viewer, requester } => {
            if visible || viewer.is(requester) { Retain } else { Remove }
        }
        I::Entry { member: true } => Retain,
        I::Entry { member: false } => Remove,
        I::RestrictedPower { viewer, beneficiary } => {
            if viewer.is(beneficiary) { Retain } else { Remove }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Field, Input::*, Set::*, Viewer, decide};

    fn named(reader: u64) -> Viewer {
        Viewer { reader: Some(reader) }
    }

    fn anonymous() -> Viewer {
        Viewer { reader: None }
    }

    #[test]
    fn outer_need_key_then_embedded_obligation() {
        let row = |viewer| decide(Need { viewer, outer: 3, beneficiary: 0 });
        assert_eq!(row(anonymous()), Skip);
        assert_eq!(row(named(0)), IncludeNeed { key: 3 });
        assert_eq!(row(named(1)), Skip);
        let project = |visible| decide(NeedEntry { visible, obligation: 9 });
        assert_eq!(project(false), Remove);
        assert_eq!(project(true), RetainAndIncludeObligation { key: 9 });
    }

    #[test]
    fn provider_sees_requests_but_not_restricted_power() {
        assert_eq!(decide(Provider { viewer: named(5), provider: 5 }), IncludeAllRequested);
        assert_eq!(decide(Provider { viewer: named(6), provider: 5 }), Skip);
        assert_eq!(decide(Provider { viewer: anonymous(), provider: 0 }), Skip);
        let power = |viewer| decide(RestrictedPower { viewer, beneficiary: 6 });
        assert_eq!(power(named(5)), Remove);
        assert_eq!(power(named(6)), Retain);
        assert_eq!(power(anonymous()), Remove);
    }

    #[test]
    fn review_requires_a_real_join_even_for_anonymous() {
        assert_eq!(decide(Review { batch_id: 3 }), ReadBatch { key: 3 });
        assert_eq!(decide(Batch { authorization_id: None }), Skip);
        assert_eq!(decide(Batch { authorization_id: Some(2) }), ReadAuthorization { key: 2 });
        let row = |viewer, reviewer| decide(Reviewer { viewer, reviewer, need_id: 4 });
        assert_eq!(row(anonymous(), None), Skip);
        assert_eq!(row(anonymous(), Some(0)), Skip);
        assert_eq!(row(named(7), None), Skip);
        assert_eq!(row(named(7), Some(8)), Skip);
        assert_eq!(row(named(7), Some(7)), IncludeNeed { key: 4 });
    }

    #[test]
    fn requester_exception_is_local_to_review() {
        let project = |visible, viewer| decide(ReviewEntry { visible, viewer, requester: 1 });
        assert_eq!(project(false, named(1)), Retain);
        assert_eq!(project(false, named(2)), Remove);
        assert_eq!(project(true, named(2)), Retain);
        assert_eq!(project(false, anonymous()), Remove);
        assert_eq!(decide(NeedEntry { visible: false, obligation: 1 }), Remove);
    }

    #[test]
    fn service_contributes_even_without_a_need() {
        let check = |viewer| decide(Service { viewer, beneficiary: 0, obligation: 7 });
        assert_eq!(check(anonymous()), Skip);
        assert_eq!(check(named(5)), Skip);
        assert_eq!(check(named(0)), IncludeObligation { key: 7 });
        assert_eq!(decide(Entry { member: true }), Retain);
        assert_eq!(decide(Entry { member: false }), Remove);
    }

    #[test]
    fn do_not_join_coverage_or_batch_entries_against_the_wrong_set() {
        let lookup = |field| decide(Lookup { field, key: 11 });
        for field in [Field::Need, Field::Requested, Field::Demand, Field::FrozenLedger,
                      Field::Allocation, Field::IntervalCoverage, Field::Review] {
            assert_eq!(lookup(field), Contains { set: VisibleNeeds, key: 11 });
        }
        for field in [Field::Service, Field::EvidenceObligation, Field::EvidenceCoverage,
                      Field::ObservationObligation, Field::ObservationCoverage] {
            assert_eq!(lookup(field), Contains { set: Obligations, key: 11 });
        }
    }

    #[test]
    fn anonymous_is_explicit_and_unknown_fields_are_rejected() {
        use serde_json::{from_value, json};
        let parse = |viewer| from_value::<super::Input>(json!({
            "kind":"provider","viewer":viewer,"provider":0
        }));
        assert!(parse(json!({})).is_err());
        assert!(parse(json!({"reader":null,"admin":true})).is_err());
        assert_eq!(decide(parse(json!({"reader":null})).unwrap()), Skip);
    }
}
