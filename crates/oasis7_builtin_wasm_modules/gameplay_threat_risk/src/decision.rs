//! One row from the frozen post-claims view. Visit wars before crises.
//! The host resolves latest rows and settled overlays, binds each result to
//! that same row and appends the target field verbatim (empty for Global).
//! Charge each key and addition in order, even for identical alliance IDs.
//! Replace the heatmap only after the full scan succeeds.
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CrisisStatus {
    Active,
    Resolved,
    TimedOut,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    War { active: bool, intensity: u32 },
    Crisis {
        status: CrisisStatus,
        severity: u32,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    AggressorAllianceId,
    DefenderAllianceId,
    CrisisKind,
    Global,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Risk {
    target: Target,
    prefix: &'static str,
    score: i64,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Skip,
    War { entries: [Risk; 3] },
    Crisis { entries: [Risk; 2] },
}

pub fn decide(input: Input) -> Decision {
    use self::Target::*;
    match input {
        Input::War {
            active: true,
            intensity,
        } => {
            let score = i64::from(intensity).saturating_mul(10).max(10);
            let alliance = |target| Risk {
                target,
                prefix: "alliance:",
                score,
            };
            Decision::War {
                entries: [
                    alliance(AggressorAllianceId),
                    alliance(DefenderAllianceId),
                    Risk {
                        target: Global,
                        prefix: "global:war",
                        score,
                    },
                ],
            }
        }
        Input::Crisis {
            status: CrisisStatus::Active,
            severity,
        } => {
            let score = i64::from(severity).saturating_mul(12).max(12);
            Decision::Crisis {
                entries: [
                    Risk {
                        target: CrisisKind,
                        prefix: "crisis:",
                        score,
                    },
                    Risk {
                        target: Global,
                        prefix: "global:crisis",
                        score,
                    },
                ],
            }
        }
        _ => Decision::Skip,
    }
}

#[cfg(test)]
mod tests {
    use super::{CrisisStatus, Decision, Input, Risk, Target::*, decide};

    #[test]
    fn inactive_wars_and_terminal_crises_never_contribute() {
        let war = Input::War {
            active: false,
            intensity: u32::MAX,
        };
        assert_eq!(decide(war), Decision::Skip);
        for status in [CrisisStatus::Resolved, CrisisStatus::TimedOut] {
            let crisis = Input::Crisis {
                status,
                severity: u32::MAX,
            };
            assert_eq!(decide(crisis), Decision::Skip);
        }
    }

    #[test]
    fn war_preserves_both_alliance_additions_before_the_global_entry() {
        for (intensity, score) in [(0, 10), (1, 10), (3, 30), (u32::MAX, 42_949_672_950)] {
            let row = Input::War {
                active: true,
                intensity,
            };
            let Decision::War { entries } = decide(row) else {
                panic!("missing war risk");
            };
            let risk = |target, prefix| Risk {
                target,
                prefix,
                score,
            };
            assert_eq!(entries[0], risk(AggressorAllianceId, "alliance:"));
            assert_eq!(entries[1], risk(DefenderAllianceId, "alliance:"));
            assert_eq!(entries[2], risk(Global, "global:war"));
        }
    }

    #[test]
    fn crisis_uses_its_own_floor_weight_and_namespace() {
        for (severity, score) in [(0, 12), (1, 12), (4, 48), (u32::MAX, 51_539_607_540)] {
            let row = Input::Crisis {
                status: CrisisStatus::Active,
                severity,
            };
            let Decision::Crisis { entries } = decide(row) else {
                panic!("missing crisis risk");
            };
            assert_eq!(entries[0].target, CrisisKind);
            assert_eq!(entries[0].prefix, "crisis:");
            assert_eq!(entries[1].target, Global);
            assert_eq!(entries[1].prefix, "global:crisis");
            assert_eq!([entries[0].score, entries[1].score], [score; 2]);
        }
    }

    #[test]
    fn input_cannot_supply_scores_or_suffixes() {
        use serde_json::{from_value, json};
        let extra = json!({"kind":"war", "active":true, "intensity":1, "score":99});
        assert!(from_value::<Input>(extra).is_err());
        let key = json!({"kind":"crisis", "status":"active", "severity":1, "suffix":"x"});
        assert!(from_value::<Input>(key).is_err());
        let legacy = json!({"kind":"crisis", "status":"timed_out", "severity":1});
        assert_eq!(decide(from_value(legacy).unwrap()), Decision::Skip);
    }
}
