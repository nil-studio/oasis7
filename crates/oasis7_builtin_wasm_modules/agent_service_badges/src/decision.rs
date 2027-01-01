//! Apply one settled fact per call. For replay start from empty counters,
//! bind the same subject, and retain exact domain-event order. For a recipe
//! scan the original paid output rows with Stack until Found or exhaustion.
//! For oversized names split at scalar boundaries. Carry the last four
//! scalars into each next chunk so even a split ASCII match survives.
//! Pass that bit to Recipe once. Direct settled facts already carry this bit.
//! For a retained-event projection, fold from zero, Merge with the stored
//! counters once, and Project the result without writing it back.
//! The host binds subject, generation and clock, commits one private result,
//! and filters the audience separately. Never forward private callsigns.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct State {
    #[serde(deserialize_with = "Option::deserialize")]
    founder: Option<u64>,
    radiation: u32,
    clutch: u32,
    streak: u32,
    best: u32,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Fact {
    Recipe { tick: u64, produced_ingot: bool },
    Courier { transit_loss: i64 },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Stack {
        amount: i64,
        material: String,
    },
    Settle {
        state: State,
        fact: Fact,
        high_radiation: bool,
        #[serde(deserialize_with = "Option::deserialize")]
        electricity: Option<i64>,
        threshold: i64,
    },
    Merge {
        stored: State,
        replay: State,
    },
    Project {
        state: State,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum Badge {
    FirstIngotFounder,
    HighRadiationCompletions(u32),
    LowBatteryClutchReturn(u32),
    ZeroLossCourierStreak(u32),
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Found,
    Next,
    Updated { state: State },
    Badges { badges: Vec<Badge> },
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    match input {
        Input::Stack { amount, material } => {
            if amount > 0 && material.to_ascii_lowercase().contains("ingot") {
                Found
            } else {
                Next
            }
        }
        Input::Settle {
            mut state,
            fact,
            high_radiation,
            electricity,
            threshold,
        } => {
            match fact {
                Fact::Recipe {
                    tick,
                    produced_ingot,
                } => {
                    if produced_ingot && state.founder.is_none() {
                        state.founder = Some(tick);
                    }
                }
                Fact::Courier { transit_loss: 0 } => {
                    state.streak = state.streak.saturating_add(1);
                    state.best = state.best.max(state.streak);
                }
                Fact::Courier { .. } => state.streak = 0,
            }
            if high_radiation {
                state.radiation = state.radiation.saturating_add(1);
            }
            let limit = if threshold > 0 { threshold } else { 15 };
            if electricity.is_some_and(|n| n > 0 && n <= limit) {
                state.clutch = state.clutch.saturating_add(1);
            }
            Updated { state }
        }
        Input::Merge { stored, replay } => Updated {
            state: State {
                founder: match (stored.founder, replay.founder) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (a, b) => a.or(b),
                },
                radiation: stored.radiation.max(replay.radiation),
                clutch: stored.clutch.max(replay.clutch),
                streak: stored.streak.max(replay.streak),
                best: stored.best.max(replay.best),
            },
        },
        Input::Project { state } => {
            let mut badges = Vec::new();
            if state.founder.is_some() {
                badges.push(Badge::FirstIngotFounder);
            }
            if state.radiation > 0 {
                badges.push(Badge::HighRadiationCompletions(state.radiation));
            }
            if state.clutch > 0 {
                badges.push(Badge::LowBatteryClutchReturn(state.clutch));
            }
            if state.streak > 0 {
                badges.push(Badge::ZeroLossCourierStreak(state.streak));
            }
            Badges { badges }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Badge, Decision::*, Fact, Input, State, decide};
    use serde_json::json;

    fn step(state: State, fact: Fact, electricity: Option<i64>, threshold: i64) -> State {
        let Updated { state } = decide(Input::Settle {
            state,
            fact,
            high_radiation: true,
            electricity,
            threshold,
        }) else {
            panic!("expected updated counters")
        };
        state
    }

    fn courier(transit_loss: i64) -> Fact {
        Fact::Courier { transit_loss }
    }

    #[test]
    fn stack_requires_positive_amount_and_ascii_substring() {
        let stack = |amount, name: &str| {
            decide(Input::Stack {
                amount,
                material: name.into(),
            })
        };
        assert_eq!(stack(1, "Fe_InGot_1"), Found);
        assert_eq!(stack(0, "ingot"), Next);
        assert_eq!(stack(-1, "INGOT"), Next);
        assert_eq!(stack(1, "İNGOT"), Next);
    }

    #[test]
    fn first_observed_tick_survives_replay_without_breaking_streak() {
        let recipe = |tick, produced_ingot| Fact::Recipe {
            tick,
            produced_ingot,
        };
        let mut s = step(State::default(), courier(0), None, 0);
        s = step(s, recipe(5, false), Some(0), 0);
        s = step(s, recipe(9, true), Some(15), 0);
        s = step(s, recipe(3, true), Some(16), -1);
        assert_eq!(s.founder, Some(9));
        assert_eq!(
            decide(Input::Project { state: s }),
            Badges {
                badges: vec![
                    Badge::FirstIngotFounder,
                    Badge::HighRadiationCompletions(4),
                    Badge::LowBatteryClutchReturn(1),
                    Badge::ZeroLossCourierStreak(1),
                ]
            }
        );
    }

    #[test]
    fn any_loss_resets_only_the_current_streak() {
        for loss in [-1, 1] {
            let s = step(State::default(), courier(0), Some(5), 4);
            let s = step(s, courier(0), Some(4), 4);
            let s = step(s, courier(loss), Some(-1), 4);
            assert_eq!((s.streak, s.best, s.clutch), (0, 2, 1));
            let s = step(s, courier(0), Some(15), -1);
            assert_eq!((s.streak, s.best, s.clutch), (1, 2, 2));
        }
    }

    #[test]
    fn historical_best_is_never_a_visible_badge_by_itself() {
        let state = State {
            best: 10,
            ..State::default()
        };
        assert_eq!(decide(Input::Project { state }), Badges { badges: vec![] });
    }

    #[test]
    fn retained_replay_does_not_double_count_or_erase_stored_history() {
        let stored = State {
            founder: Some(9),
            radiation: 7,
            clutch: 1,
            streak: 0,
            best: 6,
        };
        let replay = State {
            founder: Some(0),
            radiation: 3,
            clutch: 4,
            streak: 2,
            best: 2,
        };
        let state = State {
            founder: Some(0),
            radiation: 7,
            clutch: 4,
            streak: 2,
            best: 6,
        };
        let merge = |stored, replay| decide(Input::Merge { stored, replay });
        assert_eq!(merge(stored, replay), Updated { state });
        assert_eq!(merge(state, replay), Updated { state });
        assert_eq!(merge(State::default(), state), Updated { state });
        assert_eq!(merge(state, State::default()), Updated { state });
    }

    #[test]
    fn saturated_counters_and_tick_zero_survive() {
        let state = State {
            founder: Some(0),
            radiation: u32::MAX,
            clutch: u32::MAX,
            streak: u32::MAX,
            best: u32::MAX,
        };
        assert_eq!(step(state, courier(0), Some(1), 1), state);
    }

    #[test]
    fn replay_wire_rejects_missing_state_and_private_fields() {
        let mut action = json!({
            "kind":"settle","state":{"radiation":0,"clutch":0,"streak":0,"best":0},
            "fact":{"kind":"courier","transit_loss":0},"high_radiation":false,
            "electricity":null,"threshold":15
        });
        assert!(serde_json::from_value::<Input>(action.clone()).is_err());
        action["state"]["founder"] = json!(null);
        let bytes = serde_cbor::to_vec(&action).unwrap();
        let result = decide(serde_cbor::from_slice(&bytes).unwrap());
        let state = State {
            streak: 1,
            best: 1,
            ..State::default()
        };
        assert_eq!(result, Updated { state });
        action["callsign"] = json!("private");
        assert!(serde_json::from_value::<Input>(action).is_err());
    }
}
