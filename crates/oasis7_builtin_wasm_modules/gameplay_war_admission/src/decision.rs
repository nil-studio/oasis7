//! DeclareWar after host origin, delegation and authorization checks.
//! Pin each continuation to the same selected action and snapshot. Keep
//! paid diagnostics, staging, debits and atomic publication on the host.
//! Never probe ahead. Failed reads and budget errors abort the candidate.
//!
//! Start with the existing risk lookup, aggressor then defender. Preserve
//! Paged's initial two-name charge separately from the later validation.
//! Only the war ID, alliance IDs and objective are trimmed. Use injective
//! handles for exact strings, including the raw initiator and member IDs.
//! Charge the raw field lengths before trimming. Charge each comparison at
//! the minimum compared byte length before passing its handles.
//!
//! Check membership in original order. For overlap the OUTER cursor is
//! the defender and the inner cursor restarts at the first attacker. Last
//! means the final comparison of the entire scan. Never deduplicate rows.
//!
//! Hot checks all wars for the aggressor, then repeats for the defender.
//! Paged walks base then staged declarations, checking settlement only on
//! active rows. Compare each stored side against each requested side in
//! native order, stopping at the first match. On NextComparison advance
//! these cursors, calling War on a new row and Exhausted at the end.
//!
//! Use current stock, including staged updates. Pass null for data first,
//! then retain the exact paid electricity value when data is requested.
//! Declare only proposes the canonical fields and costs for WarDeclared.
//! Neither the advisory quote nor the M5 settlement result grants admission.
use serde::{Deserialize, Serialize};

type Key = u64;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Aggressor,
    Defender,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Scan {
    HotAggressor,
    HotDefender,
    Paged,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Resource {
    Electricity,
    Data,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Risk {
        side: Side,
        frozen: bool,
    },
    Actor {
        exists: bool,
    },
    WarId {
        empty: bool,
    },
    Duplicate {
        exists: bool,
    },
    Names {
        aggressor_empty: bool,
        defender_empty: bool,
    },
    CompareNames {
        aggressor: Key,
        defender: Key,
    },
    Alliance {
        side: Side,
        #[serde(deserialize_with = "Option::deserialize")]
        members: Option<u64>,
    },
    Member {
        initiator: Key,
        attacker: Key,
        last: bool,
    },
    Overlap {
        defender: Key,
        attacker: Key,
        last: bool,
    },
    Objective {
        empty: bool,
        intensity: u32,
        paged: bool,
    },
    War {
        scan: Scan,
        active: bool,
    },
    Settlement {
        settled: bool,
    },
    CompareSide {
        stored: Key,
        requested: Key,
    },
    Exhausted {
        scan: Scan,
        intensity: u32,
    },
    Balance {
        intensity: u32,
        electricity: i64,
        #[serde(deserialize_with = "Option::deserialize")]
        data: Option<i64>,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    ReadDefenderRisk,
    Frozen,
    ReadActor,
    MissingActor,
    PayWarId,
    EmptyWarId,
    ReadWarId,
    DuplicateWar,
    PayNames,
    EmptyAllianceId,
    PayNameComparison,
    SameAlliance,
    ReadAlliance {
        side: Side,
    },
    MissingAlliance {
        side: Side,
    },
    TooSmall {
        side: Side,
    },
    CompareMember,
    WrongInitiator,
    CompareOverlap,
    SharedMember,
    PayObjective,
    EmptyObjective,
    ZeroIntensity,
    ExcessiveIntensity,
    ScanWars {
        scan: Scan,
    },
    NextWar,
    ReadSettlement,
    CompareSide,
    NextComparison,
    ActiveConflict,
    ReadElectricity {
        required: i64,
    },
    ReadData {
        required: i64,
    },
    Insufficient {
        resource: Resource,
        required: i64,
        available: i64,
    },
    Declare {
        intensity: u32,
        electricity: i64,
        data: i64,
    },
    InvalidContinuation,
}

fn costs(intensity: u32) -> Option<(i64, i64)> {
    if !(1..=10).contains(&intensity) {
        return None;
    }
    let n = i64::from(intensity);
    Some((12 + 4 * n, 8 + 3 * n))
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Side::*;
    match input {
        Input::Risk { frozen: true, .. } => Frozen,
        Input::Risk { side: Aggressor, .. } => ReadDefenderRisk,
        Input::Risk { .. } => ReadActor,
        Input::Actor { exists: false } => MissingActor,
        Input::Actor { exists: true } => PayWarId,
        Input::WarId { empty: true } => EmptyWarId,
        Input::WarId { empty: false } => ReadWarId,
        Input::Duplicate { exists: true } => DuplicateWar,
        Input::Duplicate { exists: false } => PayNames,
        Input::Names {
            aggressor_empty: false,
            defender_empty: false,
        } => PayNameComparison,
        Input::Names { .. } => EmptyAllianceId,
        Input::CompareNames {
            aggressor,
            defender,
        } => {
            if aggressor == defender {
                return SameAlliance;
            }
            ReadAlliance { side: Aggressor }
        }
        Input::Alliance { side, members } => match members {
            None => MissingAlliance { side },
            Some(0 | 1) => TooSmall { side },
            Some(_) => match side {
                Aggressor => CompareMember,
                Defender => CompareOverlap,
            },
        },
        Input::Member {
            initiator,
            attacker,
            last,
        } => {
            if initiator == attacker {
                ReadAlliance { side: Defender }
            } else if last {
                WrongInitiator
            } else {
                CompareMember
            }
        }
        Input::Overlap {
            defender,
            attacker,
            last,
        } => {
            if defender == attacker {
                SharedMember
            } else if last {
                PayObjective
            } else {
                CompareOverlap
            }
        }
        Input::Objective { empty: true, .. } => EmptyObjective,
        Input::Objective { intensity: 0, .. } => ZeroIntensity,
        Input::Objective { intensity, paged, .. } => {
            if intensity > 10 {
                return ExcessiveIntensity;
            }
            ScanWars {
                scan: if paged {
                    Scan::Paged
                } else {
                    Scan::HotAggressor
                },
            }
        }
        Input::War { active: false, .. } | Input::Settlement { settled: true } => NextWar,
        Input::War { scan: Scan::Paged, .. } => ReadSettlement,
        Input::War { .. } | Input::Settlement { settled: false } => CompareSide,
        Input::CompareSide { stored, requested } => {
            if stored == requested {
                ActiveConflict
            } else {
                NextComparison
            }
        }
        Input::Exhausted { scan, intensity } => {
            let Some((required, _)) = costs(intensity) else {
                return InvalidContinuation;
            };
            match scan {
                Scan::HotAggressor => ScanWars {
                    scan: Scan::HotDefender,
                },
                Scan::HotDefender | Scan::Paged => ReadElectricity { required },
            }
        }
        Input::Balance {
            intensity,
            electricity,
            data,
        } => {
            let Some((power, data_cost)) = costs(intensity) else {
                return InvalidContinuation;
            };
            if electricity < power {
                if data.is_some() {
                    return InvalidContinuation;
                }
                return Insufficient {
                    resource: Resource::Electricity,
                    required: power,
                    available: electricity,
                };
            }
            let Some(available) = data else {
                return ReadData { required: data_cost };
            };
            if available < data_cost {
                return Insufficient {
                    resource: Resource::Data,
                    required: data_cost,
                    available,
                };
            }
            Declare {
                intensity,
                electricity: power,
                data: data_cost,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Decision::*;
    use super::Scan::*;
    use super::Side::*;
    use super::{Input, Resource, decide};
    use serde_json::json;

    #[test]
    fn freeze_precedes_actor_and_actor_precedes_id_charge() {
        let risk = |side, frozen| decide(Input::Risk { side, frozen });
        assert_eq!(risk(Aggressor, true), Frozen);
        assert_eq!(risk(Aggressor, false), ReadDefenderRisk);
        assert_eq!(risk(Defender, true), Frozen);
        assert_eq!(risk(Defender, false), ReadActor);
        assert_eq!(decide(Input::Actor { exists: false }), MissingActor);
        assert_eq!(decide(Input::Actor { exists: true }), PayWarId);
    }

    #[test]
    fn duplicate_before_alliance_validation_and_separate_name_charge() {
        assert_eq!(decide(Input::WarId { empty: true }), EmptyWarId);
        assert_eq!(decide(Input::WarId { empty: false }), ReadWarId);
        assert_eq!(decide(Input::Duplicate { exists: true }), DuplicateWar);
        assert_eq!(decide(Input::Duplicate { exists: false }), PayNames);
        let names = |aggressor_empty, defender_empty| {
            decide(Input::Names {
                aggressor_empty,
                defender_empty,
            })
        };
        assert_eq!(names(false, true), EmptyAllianceId);
        assert_eq!(names(true, false), EmptyAllianceId);
        assert_eq!(names(false, false), PayNameComparison);
        let check = |defender| {
            decide(Input::CompareNames {
                aggressor: 1,
                defender,
            })
        };
        assert_eq!(check(1), SameAlliance);
        assert_eq!(check(2), ReadAlliance { side: Aggressor });
    }

    #[test]
    fn missing_and_small_are_distinct_and_only_a_member_opens_defender() {
        let read = |side, members| decide(Input::Alliance { side, members });
        for side in [Aggressor, Defender] {
            assert_eq!(read(side, None), MissingAlliance { side });
            assert_eq!(read(side, Some(0)), TooSmall { side });
            assert_eq!(read(side, Some(1)), TooSmall { side });
        }
        assert_eq!(read(Aggressor, Some(2)), CompareMember);
        let member = |attacker, last| {
            decide(Input::Member {
                initiator: 8,
                attacker,
                last,
            })
        };
        assert_eq!(member(1, false), CompareMember);
        assert_eq!(member(1, true), WrongInitiator);
        assert_eq!(member(8, true), ReadAlliance { side: Defender });
        assert_eq!(read(Defender, Some(17)), CompareOverlap);
    }

    #[test]
    fn objective_is_paid_only_after_the_entire_disjoint_scan() {
        let pair = |attacker, last| {
            decide(Input::Overlap {
                defender: 1,
                attacker,
                last,
            })
        };
        assert_eq!(pair(1, false), SharedMember);
        assert_eq!(pair(1, true), SharedMember);
        assert_eq!(pair(2, false), CompareOverlap);
        assert_eq!(pair(2, true), PayObjective);
        let objective = |empty, intensity, paged| {
            decide(Input::Objective {
                empty,
                intensity,
                paged,
            })
        };
        assert_eq!(objective(true, 0, true), EmptyObjective);
        assert_eq!(objective(false, 0, true), ZeroIntensity);
        assert_eq!(objective(false, 11, false), ExcessiveIntensity);
        assert_eq!(objective(false, 10, true), ScanWars { scan: Paged });
        assert_eq!(objective(false, 1, false), ScanWars { scan: HotAggressor });
    }

    #[test]
    fn active_paged_rows_need_settlement_visible_in_the_current_frame() {
        let row = |scan, active| decide(Input::War { scan, active });
        assert_eq!(row(Paged, false), NextWar);
        assert_eq!(row(Paged, true), ReadSettlement);
        assert_eq!(decide(Input::Settlement { settled: true }), NextWar);
        assert_eq!(decide(Input::Settlement { settled: false }), CompareSide);
        assert_eq!(row(HotAggressor, true), CompareSide);
        assert_eq!(row(HotDefender, false), NextWar);
        let side = |stored| {
            decide(Input::CompareSide {
                stored,
                requested: 7,
            })
        };
        assert_eq!(side(6), NextComparison);
        assert_eq!(side(7), ActiveConflict);
    }

    #[test]
    fn only_hot_restarts_the_war_scan_before_mobilization() {
        let end = |scan| decide(Input::Exhausted { scan, intensity: 2 });
        assert_eq!(end(HotAggressor), ScanWars { scan: HotDefender });
        assert_eq!(end(HotDefender), ReadElectricity { required: 20 });
        assert_eq!(end(Paged), ReadElectricity { required: 20 });
    }

    #[test]
    fn enforce_electricity_before_data_and_preserve_negative_stock() {
        let check = |electricity, data| {
            decide(Input::Balance {
                intensity: 1,
                electricity,
                data,
            })
        };
        assert_eq!(
            check(i64::MIN, None),
            Insufficient {
                resource: Resource::Electricity,
                required: 16,
                available: i64::MIN,
            }
        );
        assert_eq!(check(15, Some(11)), InvalidContinuation);
        assert_eq!(check(16, None), ReadData { required: 11 });
        assert_eq!(
            check(16, Some(-1)),
            Insufficient {
                resource: Resource::Data,
                required: 11,
                available: -1,
            }
        );
    }

    #[test]
    fn exact_funding_is_sufficient_at_each_admissible_intensity() {
        let funded = |intensity, electricity, data| {
            decide(Input::Balance {
                intensity,
                electricity,
                data: Some(data),
            })
        };
        for intensity in 1..=10 {
            let electricity = 12 + 4 * i64::from(intensity);
            let data = 8 + 3 * i64::from(intensity);
            assert_eq!(
                funded(intensity, electricity, data),
                Declare {
                    intensity,
                    electricity,
                    data,
                }
            );
        }
        assert_eq!(funded(0, 52, 38), InvalidContinuation);
        assert_eq!(funded(u32::MAX, 52, 38), InvalidContinuation);
    }

    #[test]
    fn data_read_must_be_explicit_and_cannot_assert_authority() {
        let mut action = json!({"kind":"balance","intensity":10,"electricity":52});
        assert!(serde_json::from_value::<Input>(action.clone()).is_err());
        action["data"] = json!(null);
        let pending = serde_json::from_value(action.clone()).unwrap();
        assert_eq!(decide(pending), ReadData { required: 38 });
        action["data"] = json!(38);
        let bytes = serde_cbor::to_vec(&action).unwrap();
        let result = decide(serde_cbor::from_slice(&bytes).unwrap());
        let expected = json!({"kind":"declare","intensity":10,"electricity":52,"data":38});
        assert_eq!(serde_json::to_value(result).unwrap(), expected);
        action["approved"] = json!(true);
        assert!(serde_json::from_value::<Input>(action).is_err());
    }
}
