//! Read-only QuoteDeclareWar after session and actor binding. Never admit
//! a declaration or reserve a conflict slot. A read failure or trap aborts.
//! Pin all steps to the same request and snapshot. Use one injective key
//! table with zero for empty. Trim only the three request IDs. Compare
//! raw member, war and queue IDs against those handles without trimming.
//!
//! Read the aggressor and then the defender before checking either size.
//! Visit aggressors until the actor matches. Then compare each aggressor
//! against defenders in source order, stopping at the first overlap.
//! On exhaustion read the two native alliance reputation totals in order,
//! preserving missing-as-zero and repeated members. Read initiator stocks.
//!
//! Scan every war in map order and then every queued declaration in FIFO
//! order. Start latest at null and retain all KeptWar and KeptDeclaration
//! rows for the original fingerprint and message, even after a blocker.
//! After the core fingerprint, request gameplay.checkpoint_supply with the
//! exact initiator debit. Pass only its bound Preview fields, or explicit
//! null on domain absence. Keep narrative, fingerprint bytes, presentation,
//! authorization and actual settlement with the original owners.
//! InconsistentRunway invalidates the quote, including any core fallback.
use serde::{Deserialize, Serialize};

type Key = u64;

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sides {
    aggressor: Key,
    defender: Key,
}

impl Sides {
    fn related(self, other: Self) -> bool {
        self.aggressor == other.aggressor
            || self.aggressor == other.defender
            || self.defender == other.aggressor
            || self.defender == other.defender
    }
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Alliance {
    members: u64,
    reputation: i64,
}

impl Alliance {
    fn score(self) -> i64 {
        i64::try_from(self.members)
            .unwrap_or(i64::MAX)
            .saturating_mul(10)
            .saturating_add(self.reputation / 10)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Runway {
    attacker_windows: u32,
    defender_windows: u32,
    attacker_wins: bool,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Request {
        actor: Key,
        sides: Sides,
        intensity: u32,
    },
    Actor {
        found: bool,
    },
    Registry {
        war_core_active: bool,
    },
    Aggressor {
        found: bool,
    },
    Sizes {
        attackers: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        defenders: Option<u64>,
    },
    Member {
        actor: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        member: Option<Key>,
    },
    Overlap {
        attacker: Key,
        defender: Key,
    },
    Resources {
        intensity: u32,
        electricity: i64,
        data: i64,
    },
    War {
        requested: Sides,
        row: Sides,
        active: bool,
        declared_at: u64,
        max_duration: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        latest: Option<u64>,
    },
    Declaration {
        requested: Sides,
        row: Sides,
    },
    Finish {
        intensity: u32,
        attackers: Alliance,
        defenders: Alliance,
        now: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        latest: Option<u64>,
        pending: bool,
        affordable: bool,
        #[serde(deserialize_with = "Option::deserialize")]
        runway: Option<Runway>,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InconsistentRunway,
    Missing,
    ReadActor,
    ReadRegistry,
    ReadAggressor,
    ReadDefender,
    ReadMember,
    ScanOverlap,
    Next,
    ScanWars {
        electricity_required: i64,
        data_required: i64,
        electricity_after: i64,
        data_after: i64,
        affordable: bool,
    },
    KeptWar {
        latest: u64,
    },
    KeptDeclaration,
    Projection {
        path: &'static str,
        attack: i64,
        defense: i64,
        margin: i64,
        minimum: Option<u32>,
        duration: u64,
        status: &'static str,
        blocked_until: u64,
        attacker_wins: bool,
        outcome: &'static str,
        risk: &'static str,
        alternative: &'static str,
        recommended: &'static str,
    },
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    match input {
        Input::Request {
            actor,
            sides,
            intensity,
        } => {
            if actor == 0
                || sides.aggressor == 0
                || sides.defender == 0
                || sides.aggressor == sides.defender
                || !(1..=10).contains(&intensity)
            {
                return Missing;
            }
            ReadActor
        }
        Input::Actor { found: false }
        | Input::Registry {
            war_core_active: true,
        }
        | Input::Aggressor { found: false } => Missing,
        Input::Actor { .. } => ReadRegistry,
        Input::Registry { .. } => ReadAggressor,
        Input::Aggressor { .. } => ReadDefender,
        Input::Sizes {
            attackers,
            defenders,
        } => {
            if attackers < 2 || defenders.unwrap_or(0) < 2 {
                return Missing;
            }
            ReadMember
        }
        Input::Member { actor, member } => match member {
            Some(id) if id == actor => ScanOverlap,
            Some(_) => ReadMember,
            None => Missing,
        },
        Input::Overlap { attacker, defender } => {
            if attacker == defender {
                return Missing;
            }
            Next
        }
        Input::Resources {
            intensity,
            electricity,
            data,
        } => {
            if !(1..=10).contains(&intensity) {
                return Missing;
            }
            let electricity_required = 12 + i64::from(intensity) * 4;
            let data_required = 8 + i64::from(intensity) * 3;
            ScanWars {
                electricity_required,
                data_required,
                electricity_after: electricity.saturating_sub(electricity_required),
                data_after: data.saturating_sub(data_required),
                affordable: electricity >= electricity_required && data >= data_required,
            }
        }
        Input::War {
            requested,
            row,
            active,
            declared_at,
            max_duration,
            latest,
        } => {
            if !active || !requested.related(row) {
                return Next;
            }
            let due = declared_at.saturating_add(max_duration.max(1));
            KeptWar {
                latest: due.max(latest.unwrap_or(0)),
            }
        }
        Input::Declaration { requested, row } => {
            if requested.related(row) {
                return KeptDeclaration;
            }
            Next
        }
        Input::Finish {
            intensity,
            attackers,
            defenders,
            now,
            latest,
            pending,
            affordable,
            runway,
        } => {
            if !(1..=10).contains(&intensity) || attackers.members < 2 || defenders.members < 2 {
                return Missing;
            }
            let duration = 6 + 2 * u64::from(intensity);
            let (status, blocked_until) = match latest {
                Some(due) => ("active_conflict", due),
                None if pending => ("pending_conflict", now),
                None => ("none", now.saturating_add(duration)),
            };
            let checkpoint = runway.is_some();
            let (attack, defense, minimum, attacker_wins) = match runway {
                Some(r) if r.attacker_wins != (r.attacker_windows > r.defender_windows) => {
                    return InconsistentRunway;
                }
                Some(r) => (
                    i64::from(r.attacker_windows),
                    i64::from(r.defender_windows),
                    None,
                    r.attacker_wins,
                ),
                None => {
                    let base = attackers.score();
                    let attack = base.saturating_add(i64::from(intensity));
                    let defense = defenders.score();
                    let wins = |&i: &u32| base.saturating_add(i64::from(i)) >= defense;
                    let minimum = (1..=10).find(wins);
                    (attack, defense, minimum, attack >= defense)
                }
            };
            let (alternative, recommended) = if latest.is_some() || pending {
                ("wait", "wait")
            } else if !affordable {
                ("gather_resources", "gather_resources")
            } else if attacker_wins {
                ("negotiate", "declare_war")
            } else if checkpoint {
                ("negotiate", "stage_checkpoint_supply")
            } else {
                ("recruit", "recruit")
            };
            let (path, outcome) = match (checkpoint, attacker_wins) {
                (false, true) => ("core_fallback", "aggressor_wins"),
                (false, false) => ("core_fallback", "defender_wins"),
                (true, true) => ("checkpoint_logistics_v1", "attacker_wins_control"),
                (true, false) => ("checkpoint_logistics_v1", "defender_holds_status_quo"),
            };
            Projection {
                path,
                attack,
                defense,
                margin: attack.saturating_sub(defense),
                minimum,
                duration,
                status,
                blocked_until,
                attacker_wins,
                outcome,
                risk: if attacker_wins {
                    "resource_and_reputation_change"
                } else {
                    "loss_resource_and_reputation"
                },
                alternative,
                recommended,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Alliance, Decision, Decision::*, Input, Runway, Sides, decide};
    use serde_json::json;

    const SIDES: Sides = Sides {
        aggressor: 1,
        defender: 2,
    };

    fn alliance(reputation: i64) -> Alliance {
        Alliance {
            members: 2,
            reputation,
        }
    }

    fn finish(
        reputation: i64,
        latest: Option<u64>,
        pending: bool,
        affordable: bool,
        runway: Option<Runway>,
    ) -> Decision {
        decide(Input::Finish {
            intensity: 2,
            attackers: alliance(0),
            defenders: alliance(reputation),
            now: 11,
            latest,
            pending,
            affordable,
            runway,
        })
    }

    #[test]
    fn request_bounds_and_active_war_core_close_the_quote_early() {
        let start = |actor, intensity| {
            decide(Input::Request {
                actor,
                sides: SIDES,
                intensity,
            })
        };
        assert_eq!(start(0, 1), Missing);
        assert_eq!(start(3, 0), Missing);
        assert_eq!(start(3, 11), Missing);
        assert_eq!(start(3, 10), ReadActor);
        assert_eq!(decide(Input::Actor { found: false }), Missing);
        assert_eq!(decide(Input::Actor { found: true }), ReadRegistry);
        let registry = |war_core_active| decide(Input::Registry { war_core_active });
        assert_eq!(registry(true), Missing);
        assert_eq!(registry(false), ReadAggressor);
    }

    #[test]
    fn both_alliances_before_member_and_disjointness_checks() {
        let sizes = |attackers, defenders| {
            decide(Input::Sizes {
                attackers,
                defenders,
            })
        };
        assert_eq!(decide(Input::Aggressor { found: true }), ReadDefender);
        assert_eq!(sizes(2, None), Missing);
        assert_eq!(sizes(1, Some(2)), Missing);
        assert_eq!(sizes(2, Some(2)), ReadMember);
        let member = |member| decide(Input::Member { actor: 7, member });
        assert_eq!(member(Some(3)), ReadMember);
        assert_eq!(member(None), Missing);
        assert_eq!(member(Some(7)), ScanOverlap);
        let pair = |defender| {
            decide(Input::Overlap {
                attacker: 7,
                defender,
            })
        };
        assert_eq!(pair(3), Next);
        assert_eq!(pair(7), Missing);
    }

    #[test]
    fn mobilization_is_advisory_even_at_negative_balances() {
        let resources = |electricity, data| {
            decide(Input::Resources {
                intensity: 2,
                electricity,
                data,
            })
        };
        assert_eq!(
            resources(20, 14),
            ScanWars {
                electricity_required: 20,
                data_required: 14,
                electricity_after: 0,
                data_after: 0,
                affordable: true,
            }
        );
        assert!(matches!(
            resources(i64::MIN, 13),
            ScanWars {
                electricity_after: i64::MIN,
                data_after: -1,
                affordable: false,
                ..
            }
        ));
    }

    #[test]
    fn keep_all_related_rows_even_when_the_latest_due_tick_is_unchanged() {
        let war = |active, defender, declared_at, max_duration, latest| {
            decide(Input::War {
                requested: SIDES,
                row: Sides {
                    aggressor: 3,
                    defender,
                },
                active,
                declared_at,
                max_duration,
                latest,
            })
        };
        assert_eq!(war(false, 1, 9, 1, None), Next);
        assert_eq!(war(true, 4, 9, 1, None), Next);
        assert_eq!(war(true, 1, 9, 0, None), KeptWar { latest: 10 });
        assert_eq!(war(true, 2, 9, 1, Some(12)), KeptWar { latest: 12 });
        assert_eq!(
            war(true, 2, u64::MAX, 1, None),
            KeptWar { latest: u64::MAX }
        );
        let queued = |aggressor| {
            decide(Input::Declaration {
                requested: SIDES,
                row: Sides {
                    aggressor,
                    defender: 3,
                },
            })
        };
        assert_eq!(queued(2), KeptDeclaration);
        assert_eq!(queued(4), Next);
    }

    #[test]
    fn active_then_queue_then_budget_and_no_fictitious_queue_deadline() {
        assert!(matches!(
            finish(0, Some(5), true, false, None),
            Projection {
                blocked_until: 5,
                status: "active_conflict",
                recommended: "wait",
                ..
            }
        ));
        assert!(matches!(
            finish(0, None, true, false, None),
            Projection {
                blocked_until: 11,
                status: "pending_conflict",
                recommended: "wait",
                ..
            }
        ));
        assert!(matches!(
            finish(0, None, false, false, None),
            Projection {
                blocked_until: 21,
                status: "none",
                recommended: "gather_resources",
                ..
            }
        ));
    }

    #[test]
    fn core_ties_win_and_unreachable_minimum_is_absent() {
        assert_eq!(alliance(-19).score(), 19);
        assert!(matches!(
            finish(29, None, false, true, None),
            Projection {
                minimum: Some(2),
                margin: 0,
                attacker_wins: true,
                recommended: "declare_war",
                ..
            }
        ));
        assert!(matches!(
            finish(100, None, false, true, None),
            Projection {
                minimum: Some(10),
                recommended: "recruit",
                ..
            }
        ));
        assert!(matches!(
            finish(110, None, false, true, None),
            Projection {
                minimum: None,
                recommended: "recruit",
                ..
            }
        ));
    }

    #[test]
    fn checkpoint_ties_hold_and_never_override_wait_or_gather() {
        let preview = |pending, affordable| {
            let runway = Runway {
                attacker_windows: 3,
                defender_windows: 3,
                attacker_wins: false,
            };
            finish(0, None, pending, affordable, Some(runway))
        };
        assert!(matches!(
            preview(false, true),
            Projection {
                minimum: None,
                margin: 0,
                outcome: "defender_holds_status_quo",
                alternative: "negotiate",
                recommended: "stage_checkpoint_supply",
                ..
            }
        ));
        assert!(matches!(
            preview(true, true),
            Projection {
                recommended: "wait",
                ..
            }
        ));
        assert!(matches!(
            preview(false, false),
            Projection {
                recommended: "gather_resources",
                ..
            }
        ));
    }

    #[test]
    fn contradictory_runway_never_falls_back_to_a_core_win() {
        for (attacker_windows, attacker_wins) in [(3, true), (4, false)] {
            let runway = Runway {
                attacker_windows,
                defender_windows: 3,
                attacker_wins,
            };
            let result = finish(0, None, false, true, Some(runway));
            assert_eq!(result, InconsistentRunway);
        }
    }

    #[test]
    fn counter_and_clock_arithmetic_saturate() {
        let attackers = Alliance {
            members: u64::MAX,
            reputation: i64::MAX,
        };
        assert!(matches!(
            decide(Input::Finish {
                intensity: 10,
                attackers,
                defenders: alliance(i64::MIN),
                now: u64::MAX,
                latest: None,
                pending: false,
                affordable: true,
                runway: None,
            }),
            Projection {
                attack: i64::MAX,
                margin: i64::MAX,
                blocked_until: u64::MAX,
                minimum: Some(1),
                ..
            }
        ));
    }

    #[test]
    fn explicit_null_and_strict_snapshot_fields_on_the_wire() {
        let mut action = json!({
            "kind":"war","requested":{"aggressor":1,"defender":2},
            "row":{"aggressor":2,"defender":3},"active":true,
            "declared_at":10,"max_duration":0
        });
        assert!(serde_json::from_value::<Input>(action.clone()).is_err());
        action["latest"] = json!(null);
        let bytes = serde_cbor::to_vec(&action).unwrap();
        let result = decide(serde_cbor::from_slice(&bytes).unwrap());
        assert_eq!(result, KeptWar { latest: 11 });
        action["row"]["approved"] = json!(true);
        assert!(serde_json::from_value::<Input>(action).is_err());
    }
}
