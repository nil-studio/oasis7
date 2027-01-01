//! Private Wave 3 steps. Bind every continuation to one paid snapshot, raw
//! request, index, cursor and prior output. Host owns verification, access,
//! evidence custody, charging, conservation and atomic publication. Failed
//! reads abort. Null means confirmed absence. Never expose handles or proofs.
//!
//! Use native trimmed byte lengths for validation only. Handles are injective
//! over raw bytes. Resolve profiles by the original org key, defaulting only
//! absent entries to active, tier None, empty evidence. Look up the receipt
//! within that profile. Compare only the three Identity fields. Replay returns
//! the current stored tier without rewriting the sample or scanning evidence.
//! Stage the whole new sample including tick and proof before Count. For each
//! pass read all values in BTreeMap key order, restarting on the pass change.
//! Keep repeated anchors and all historical rows. Publish only on Recognized.
//!
//! Stage Dissolving before probing the monument. Reuse the exact first archive
//! if present. Otherwise bind the stored tier, original org and supplied tick,
//! then copy every raw map key in order, never the embedded receipt ID. Keep
//! the profile intact. A monument never enters the distributable estate.
//! Quote is a profile accessor without a mode guard. The separate public
//! projection retains its own mode, membership and visibility checks.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Write {
    Record,
    ChangePhase,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Field {
    Receipt,
    Org,
    Anchor,
    PhaseOrg,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    ActiveOperating,
    ProtectedDormancy,
    RestrictedContinuity,
    Dissolving,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    None,
    T1CovenantWorkshop,
    T2CorridorSyndicate,
    T3SectorWatch,
}

#[derive(Clone, Copy, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Evidence {
    ExternalContractFulfillment,
    CoAuthoredBlueprintOrCorridorDelivery,
    StormRescueOrPublicDepotBuild,
}

#[derive(Clone, Copy, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    org: u64,
    anchor: u64,
    category: Evidence,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Pass {
    Corridor,
    Public,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Cursor {
    pass: Pass,
    total: u64,
    index: u64,
    corridor: u64,
    public: u64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Start {
        active: bool,
        write: Write,
    },
    Identifier {
        field: Field,
        trimmed: u64,
    },
    Proof {
        verified: bool,
        org: u64,
        anchor: u64,
    },
    Profile {
        #[serde(deserialize_with = "Option::deserialize")]
        phase: Option<Phase>,
    },
    Receipt {
        sample: Identity,
        #[serde(deserialize_with = "Option::deserialize")]
        stored: Option<Identity>,
    },
    Count {
        total: u64,
    },
    Row {
        cursor: Cursor,
        category: Evidence,
    },
    Change {
        #[serde(deserialize_with = "Option::deserialize")]
        current: Option<Phase>,
        next: Phase,
    },
    Monument {
        found: bool,
    },
    Freeze {
        tier: Tier,
        tick: u64,
    },
    Key {
        #[serde(deserialize_with = "Option::deserialize")]
        receipt: Option<u64>,
    },
    Quote {
        tier: Tier,
    },
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    LegacyRuleModeDisabled,
    InvalidContinuation,
    ReadId {
        field: Field,
    },
    InvalidIdentifier,
    ReadProof,
    InternalOrDeclarativeEvidenceRejected,
    ReadProfile,
    OrgMilestonePausedOrDissolving,
    ReadReceipt,
    ReplayStoredTier,
    SemanticConflict,
    StageSampleThenCount,
    ReadRow {
        cursor: Cursor,
    },
    Recognized {
        tier: Tier,
    },
    ReadContinuity,
    SetPhase {
        phase: Phase,
    },
    DissolveThenReadMonument,
    ReplayMonument,
    ReadFrozenProfile,
    BeginArchive {
        frozen_tier: Tier,
        frozen_at_tick: u64,
    },
    AppendReference {
        receipt: u64,
    },
    SaveMonument {
        enters_distributable_estate: bool,
    },
    Prefill {
        code: Option<&'static str>,
        production_bonus_bps: u32,
        tax_discount_bps: u32,
        governance_voting_bonus_bps: u32,
        slot_cap_bonus: u8,
    },
}

fn row(mut c: Cursor, category: Evidence) -> Decision {
    use self::Decision::*;
    if c.index >= c.total {
        return InvalidContinuation;
    }
    match c.pass {
        Pass::Corridor => {
            if c.corridor > c.index || c.public != 0 {
                return InvalidContinuation;
            }
            c.corridor += u64::from(category == Evidence::CoAuthoredBlueprintOrCorridorDelivery);
        }
        Pass::Public => {
            if c.public > c.index || c.corridor > c.total {
                return InvalidContinuation;
            }
            c.public += u64::from(category == Evidence::StormRescueOrPublicDepotBuild);
            if c.public > c.total - c.corridor {
                return InvalidContinuation;
            }
        }
    }
    c.index += 1;
    if c.index == c.total {
        if c.pass == Pass::Public {
            let tier = if c.total >= 6 && c.corridor >= 2 && c.public >= 2 {
                Tier::T3SectorWatch
            } else if c.total >= 4 && c.corridor >= 2 {
                Tier::T2CorridorSyndicate
            } else if c.total >= 2 {
                Tier::T1CovenantWorkshop
            } else {
                Tier::None
            };
            return Recognized { tier };
        }
        c.pass = Pass::Public;
        c.index = 0;
    }
    ReadRow { cursor: c }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;
    use self::Phase::*;
    let read = |field| ReadId { field };
    match input {
        I::Start { active: false, .. } => LegacyRuleModeDisabled,
        I::Start { write, .. } => match write {
            Write::Record => read(Field::Receipt),
            Write::ChangePhase => read(Field::PhaseOrg),
        },
        I::Identifier { trimmed: 0, .. } => InvalidIdentifier,
        I::Identifier { field, .. } => match field {
            Field::Receipt => read(Field::Org),
            Field::Org => read(Field::Anchor),
            Field::Anchor => ReadProof,
            Field::PhaseOrg => ReadContinuity,
        },
        I::Proof {
            verified,
            org,
            anchor,
        } => {
            if !verified || org == anchor {
                InternalOrDeclarativeEvidenceRejected
            } else {
                ReadProfile
            }
        }
        I::Profile { phase } => match phase.unwrap_or(ActiveOperating) {
            ActiveOperating => ReadReceipt,
            _ => OrgMilestonePausedOrDissolving,
        },
        I::Receipt { sample, stored } => match stored {
            Some(prior) if prior == sample => ReplayStoredTier,
            Some(_) => SemanticConflict,
            None => StageSampleThenCount,
        },
        I::Count { total: 0 } => InvalidContinuation,
        I::Count { total } => ReadRow {
            cursor: Cursor {
                pass: Pass::Corridor,
                total,
                index: 0,
                corridor: 0,
                public: 0,
            },
        },
        I::Row { cursor, category } => row(cursor, category),
        I::Change { current, next } => {
            if current == Some(Dissolving) && next != Dissolving {
                OrgMilestonePausedOrDissolving
            } else if next == Dissolving {
                DissolveThenReadMonument
            } else {
                SetPhase { phase: next }
            }
        }
        I::Monument { found: true } => ReplayMonument,
        I::Monument { found: false } => ReadFrozenProfile,
        I::Freeze { tier, tick } => BeginArchive {
            frozen_tier: tier,
            frozen_at_tick: tick,
        },
        I::Key { receipt } => match receipt {
            Some(receipt) => AppendReference { receipt },
            None => SaveMonument {
                enters_distributable_estate: false,
            },
        },
        I::Quote { tier } => Prefill {
            code: match tier {
                Tier::None => None,
                Tier::T1CovenantWorkshop => Some("prefill.covenant_workshop.v1"),
                Tier::T2CorridorSyndicate => Some("prefill.corridor_syndicate.v1"),
                Tier::T3SectorWatch => Some("prefill.sector_watch.v1"),
            },
            production_bonus_bps: 0,
            tax_discount_bps: 0,
            governance_voting_bonus_bps: 0,
            slot_cap_bonus: 0,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::Decision::*;
    use super::Evidence::*;
    use super::Input as I;
    use super::Phase::*;
    use super::*;
    use serde_json::json;

    #[test]
    fn mode_and_identifiers_precede_proof() {
        let write = Write::Record;
        let start = |active| decide(I::Start { active, write });
        assert_eq!(start(false), LegacyRuleModeDisabled);
        let field = Field::Receipt;
        assert_eq!(start(true), ReadId { field });
        let id = |field, trimmed| decide(I::Identifier { field, trimmed });
        assert_eq!(id(Field::Org, 0), InvalidIdentifier);
        assert_eq!(id(Field::Anchor, 1), ReadProof);
        assert_eq!(id(Field::PhaseOrg, 1), ReadContinuity);
    }

    #[test]
    fn verified_external_and_operating_before_replay() {
        let proof = |verified, anchor| {
            decide(I::Proof {
                verified,
                org: 1,
                anchor,
            })
        };
        assert_eq!(proof(false, 2), InternalOrDeclarativeEvidenceRejected);
        assert_eq!(proof(true, 1), InternalOrDeclarativeEvidenceRejected);
        assert_eq!(proof(true, 2), ReadProfile);
        let profile = |phase| decide(I::Profile { phase });
        assert_eq!(profile(None), ReadReceipt);
        for phase in [RestrictedContinuity, ProtectedDormancy, Dissolving] {
            assert_eq!(profile(Some(phase)), OrgMilestonePausedOrDissolving);
        }
    }

    #[test]
    fn replay_uses_only_the_identity_at_the_raw_receipt_key() {
        let sample = Identity {
            org: 1,
            anchor: 2,
            category: ExternalContractFulfillment,
        };
        let read = |stored| decide(I::Receipt { sample, stored });
        assert_eq!(read(None), StageSampleThenCount);
        assert_eq!(read(Some(sample)), ReplayStoredTier);
        let mut prior = sample;
        prior.category = StormRescueOrPublicDepotBuild;
        assert_eq!(read(Some(prior)), SemanticConflict);
        prior = sample;
        prior.anchor = 3;
        assert_eq!(read(Some(prior)), SemanticConflict);
        prior = sample;
        prior.org = 3;
        assert_eq!(read(Some(prior)), SemanticConflict);
    }

    fn scan(rows: &[Evidence]) -> Decision {
        let total = rows.len() as u64;
        let mut next = decide(I::Count { total });
        for pass in [Pass::Corridor, Pass::Public] {
            for (i, &category) in rows.iter().enumerate() {
                let ReadRow { cursor } = next else {
                    panic!("early termination")
                };
                assert_eq!((cursor.pass, cursor.index), (pass, i as u64));
                next = decide(I::Row { cursor, category });
            }
        }
        next
    }

    #[test]
    fn two_complete_passes_include_the_new_row_at_each_threshold() {
        let a = ExternalContractFulfillment;
        let b = CoAuthoredBlueprintOrCorridorDelivery;
        let c = StormRescueOrPublicDepotBuild;
        let result = |tier| Recognized { tier };
        assert_eq!(scan(&[a]), result(Tier::None));
        assert_eq!(scan(&[a, a]), result(Tier::T1CovenantWorkshop));
        assert_eq!(scan(&[a, b, b, c]), result(Tier::T2CorridorSyndicate));
        assert_eq!(scan(&[a, a, b, b, c, c]), result(Tier::T3SectorWatch));
        assert_eq!(scan(&[a, a, b, c, c, c]), result(Tier::T1CovenantWorkshop));
        assert_eq!(scan(&[a, a, a, b, b, c]), result(Tier::T2CorridorSyndicate));
    }

    #[test]
    fn inconsistent_cursor_or_empty_overlay_aborts() {
        assert_eq!(scan(&[]), InvalidContinuation);
        let mut c = Cursor {
            total: u64::MAX,
            index: u64::MAX,
            pass: Pass::Public,
            corridor: u64::MAX,
            public: 0,
        };
        assert_eq!(row(c, ExternalContractFulfillment), InvalidContinuation);
        c.index -= 1;
        assert_eq!(row(c, StormRescueOrPublicDepotBuild), InvalidContinuation);
    }

    #[test]
    fn only_dissolution_is_irreversible() {
        let change = |current, next| decide(I::Change { current, next });
        let phase = ActiveOperating;
        assert_eq!(change(Some(ProtectedDormancy), phase), SetPhase { phase });
        let refused = OrgMilestonePausedOrDissolving;
        assert_eq!(change(Some(Dissolving), phase), refused);
        assert_eq!(change(None, Dissolving), DissolveThenReadMonument);
        let again = change(Some(Dissolving), Dissolving);
        assert_eq!(again, DissolveThenReadMonument);
        assert_eq!(decide(I::Monument { found: true }), ReplayMonument);
    }

    #[test]
    fn freeze_keeps_the_tier_tick_and_raw_map_keys_outside_estate() {
        assert_eq!(decide(I::Monument { found: false }), ReadFrozenProfile);
        let tier = Tier::T3SectorWatch;
        assert_eq!(
            decide(I::Freeze { tier, tick: 99 }),
            BeginArchive {
                frozen_tier: tier,
                frozen_at_tick: 99,
            }
        );
        let key = |receipt| decide(I::Key { receipt });
        assert_eq!(key(Some(0)), AppendReference { receipt: 0 });
        assert_eq!(
            key(None),
            SaveMonument {
                enters_distributable_estate: false,
            }
        );
    }

    #[test]
    fn prefill_does_not_grant_bonuses() {
        let tier = Tier::T2CorridorSyndicate;
        assert_eq!(
            decide(I::Quote { tier }),
            Prefill {
                code: Some("prefill.corridor_syndicate.v1"),
                production_bonus_bps: 0,
                tax_discount_bps: 0,
                governance_voting_bonus_bps: 0,
                slot_cap_bonus: 0,
            }
        );
    }

    #[test]
    fn final_public_row_round_trips_and_missing_facts_fail() {
        let input = json!({
            "kind":"row", "category":"storm_rescue_or_public_depot_build",
            "cursor":{"pass":"public","total":6,"index":5,"corridor":2,"public":1}
        });
        let wire = serde_cbor::to_vec(&input).unwrap();
        let result = decide(serde_cbor::from_slice(&wire).unwrap());
        let expected = json!({"kind":"recognized","tier":"t3_sector_watch"});
        assert_eq!(serde_json::to_value(result).unwrap(), expected);
        assert!(serde_json::from_value::<I>(json!({"kind":"key"})).is_err());
    }
}
