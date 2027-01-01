//! Ready selection only. The host authenticates policy, scheduler and wakes,
//! prunes stale bindings and checks committed evidence in original active order.
//! Neither starvation nor an untimed wake may bypass that check.
//!
//! Freeze one snapshot across all pages. Agent ordinals are dense lexical ranks
//! of every distinct active and backpressure agent before filtering. Map a
//! missing or stale cursor to null. Continuation ordinals preserve lexical
//! order and equality. Never derive ranks independently per page.
//!
//! Pass eligible rows in active order, starting at zero, including an empty
//! page if none qualify. Merge all ranked runs lexicographically before serving.
//! Bind each Serve to the next merged key, with per-round counts initially zero.
//! Only Take advances the counts and cursor. Stop on full. InvalidInput is
//! fatal. Bind key[8] to the frozen eligible row and key[5] to its agent.
//! The host checks identity, meters reads and calls and moves selected wakes to
//! in-flight atomically with clock and cursor updates. Discard on failure.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Wake {
    agent: u64,
    continuation: u64,
    next_wake_tick: u64,
    starvation_deadline_tick: u64,
    eligible_since_tick: u64,
    initial_priority: i64,
    wake_seq: u64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Rank {
        tick: u64,
        logical_tick: u64,
        aging_after_ticks: u64,
        agents: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        cursor: Option<u64>,
        start: u64,
        wakes: Vec<Wake>,
    },
    Serve {
        key: [u64; 9],
        max_total: u64,
        max_per_agent: u64,
        selected: u64,
        served: u64,
        cursor_seq: u64,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidInput,
    Ranked {
        logical_tick: u64,
        next_start: u64,
        keys: Vec<[u64; 9]>,
    },
    Stop,
    Skip,
    Take {
        selected: u64,
        served: u64,
        last_agent: u64,
        cursor_seq: u64,
        full: bool,
    },
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    match input {
        Input::Rank {
            tick,
            logical_tick,
            aging_after_ticks,
            agents,
            cursor,
            start,
            wakes,
        } => {
            if wakes.len() > 16 || cursor.is_some_and(|id| id >= agents) {
                return InvalidInput;
            }
            let Some(next_start) = start.checked_add(wakes.len() as u64) else {
                return InvalidInput;
            };
            let now = logical_tick.max(tick);
            let first = match cursor {
                Some(id) if id + 1 < agents => id + 1,
                _ => 0,
            };
            let mut keys = Vec::with_capacity(wakes.len());
            for (index, wake) in wakes.into_iter().enumerate() {
                if wake.agent >= agents {
                    return InvalidInput;
                }
                let next = wake.next_wake_tick;
                let deadline = wake.starvation_deadline_tick;
                if next > tick && deadline > tick && next != u64::MAX {
                    continue;
                }
                let age = now.saturating_sub(wake.eligible_since_tick);
                let steps = age.checked_div(aging_after_ticks).unwrap_or(age);
                let promotion = i64::try_from(steps).unwrap_or(i64::MAX);
                let priority = wake.initial_priority.saturating_add(promotion).clamp(0, 7);
                let distance = if wake.agent >= first {
                    wake.agent - first
                } else {
                    agents - (first - wake.agent)
                };
                keys.push([
                    u64::from(deadline > now),
                    next,
                    7 - priority as u64,
                    deadline,
                    distance,
                    wake.agent,
                    wake.continuation,
                    wake.wake_seq,
                    // Preserve stable ties even across runs and skipped rows.
                    start + index as u64,
                ]);
            }
            keys.sort_unstable();
            Ranked {
                logical_tick: now,
                next_start,
                keys,
            }
        }
        Input::Serve {
            key,
            max_total,
            max_per_agent,
            selected,
            served,
            cursor_seq,
        } => {
            if selected >= max_total {
                return Stop;
            }
            if served >= max_per_agent {
                return Skip;
            }
            Take {
                selected: selected + 1,
                served: served + 1,
                last_agent: key[5],
                cursor_seq: cursor_seq.saturating_add(1),
                full: selected + 1 == max_total,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision, Decision::*, Input, Wake, decide};
    use serde_json::json;

    fn wake(agent: u64) -> Wake {
        Wake {
            agent,
            continuation: 3,
            next_wake_tick: 8,
            starvation_deadline_tick: 14,
            eligible_since_tick: 4,
            initial_priority: 0,
            wake_seq: 6,
        }
    }

    fn rank(start: u64, wakes: Vec<Wake>) -> Decision {
        decide(Input::Rank {
            tick: 10,
            logical_tick: 9,
            aging_after_ticks: 2,
            agents: 3,
            cursor: Some(1),
            start,
            wakes,
        })
    }

    fn keys(decision: Decision) -> Vec<[u64; 9]> {
        let Ranked { keys, .. } = decision else {
            panic!("expected a ranked page");
        };
        keys
    }

    #[test]
    fn json_and_cbor_preserve_the_private_wire_shape() {
        let action = json!({
            "kind":"rank","tick":10,"logical_tick":9,"aging_after_ticks":2,
            "agents":3,"cursor":1,"start":4,"wakes":[{
                "agent":0,"continuation":3,"next_wake_tick":8,
                "starvation_deadline_tick":14,"eligible_since_tick":4,
                "initial_priority":0,"wake_seq":6
            }]
        });
        let expected = json!({
            "kind":"ranked","logical_tick":10,"next_start":5,
            "keys":[[1,8,4,14,1,0,3,6,4]]
        });
        let bytes = serde_cbor::to_vec(&action).unwrap();
        let cbor = decide(serde_cbor::from_slice(&bytes).unwrap());
        let decoded = decide(serde_json::from_value(action).unwrap());
        assert_eq!(cbor, decoded);
        let result = serde_cbor::to_vec(&cbor).unwrap();
        let value: serde_json::Value = serde_cbor::from_slice(&result).unwrap();
        assert_eq!(value, expected);
        assert_eq!(serde_json::to_value(decoded).unwrap(), expected);
    }

    #[test]
    fn empty_round_advances_time_and_requires_explicit_absent_cursor() {
        let mut action = json!({
            "kind":"rank","tick":9,"logical_tick":2,"aging_after_ticks":1,
            "agents":0,"start":0,"wakes":[]
        });
        assert!(serde_json::from_value::<Input>(action.clone()).is_err());
        action["cursor"] = json!(null);
        assert_eq!(
            decide(serde_json::from_value(action.clone()).unwrap()),
            Ranked {
                logical_tick: 9,
                next_start: 0,
                keys: vec![],
            }
        );
        action["authorized"] = json!(true);
        assert!(serde_json::from_value::<Input>(action).is_err());
    }

    #[test]
    fn readiness_uses_raw_tick_but_due_order_uses_logical_time() {
        let mut future = wake(0);
        future.next_wake_tick = 12;
        let mut untimed = future;
        untimed.next_wake_tick = u64::MAX;
        let mut ordinary = wake(1);
        ordinary.starvation_deadline_tick = 21;
        let page = decide(Input::Rank {
            tick: 10,
            logical_tick: 20,
            aging_after_ticks: 2,
            agents: 3,
            cursor: None,
            start: 7,
            wakes: vec![future, ordinary, untimed],
        });
        assert_eq!(
            page,
            Ranked {
                logical_tick: 20,
                next_start: 10,
                keys: vec![[0, u64::MAX, 0, 14, 0, 0, 3, 6, 9], [1, 8, 0, 21, 1, 1, 3, 6, 8]],
            }
        );
    }

    #[test]
    fn starvation_admits_a_future_tick_then_next_precedes_priority() {
        let mut due = wake(1);
        due.next_wake_tick = 99;
        due.starvation_deadline_tick = 10;
        let mut older = wake(0);
        older.initial_priority = i64::MAX;
        older.next_wake_tick = 9;
        let rows = keys(rank(0, vec![older, wake(2), due]));
        let order: Vec<_> = rows.iter().map(|key| key[8]).collect();
        assert_eq!(order, [2, 1, 0]);
    }

    #[test]
    fn promotion_saturates_before_addition_and_zero_interval_uses_age() {
        let mut low = wake(0);
        low.initial_priority = i64::MIN;
        let mut high = wake(1);
        high.initial_priority = i64::MAX;
        let rows = keys(decide(Input::Rank {
            tick: u64::MAX,
            logical_tick: 0,
            aging_after_ticks: 0,
            agents: 2,
            cursor: Some(1),
            start: 0,
            wakes: vec![low, high],
        }));
        assert_eq!((rows[0][2], rows[1][2]), (0, 7));
    }

    #[test]
    fn pages_share_the_original_ring_and_stable_ties() {
        let mut merged = keys(rank(0, vec![wake(1), wake(0)]));
        merged.extend(keys(rank(2, vec![wake(2), wake(0)])));
        merged.sort_unstable();
        let all = keys(rank(0, vec![wake(1), wake(0), wake(2), wake(0)]));
        assert_eq!(merged, all);
        let order: Vec<_> = all.iter().map(|key| key[8]).collect();
        assert_eq!(order, [2, 1, 3, 0]);
    }

    #[test]
    fn deadline_precedes_continuation_then_sequence() {
        let mut early = wake(1);
        early.starvation_deadline_tick = 13;
        let mut first = wake(1);
        first.continuation = 2;
        let mut lower = wake(1);
        lower.wake_seq = 1;
        let rows = keys(rank(0, vec![wake(1), lower, first, early]));
        let order: Vec<_> = rows.iter().map(|key| key[8]).collect();
        assert_eq!(order, [3, 2, 1, 0]);
    }

    #[test]
    fn malformed_pages_cannot_return_partial_plans() {
        assert_eq!(rank(0, vec![wake(0), wake(3)]), InvalidInput);
        assert_eq!(rank(u64::MAX, vec![wake(1)]), InvalidInput);
        assert_eq!(rank(0, vec![wake(1); 17]), InvalidInput);
        assert_eq!(keys(rank(0, vec![wake(1); 16])).len(), 16);
    }

    #[test]
    fn only_take_advances_counts_and_cursor_and_total_stops_before_skip() {
        let key = keys(rank(0, vec![wake(2)]))[0];
        let serve = |selected, served| {
            decide(Input::Serve {
                key,
                max_total: 2,
                max_per_agent: 1,
                selected,
                served,
                cursor_seq: u64::MAX,
            })
        };
        assert_eq!(
            serve(0, 0),
            Take {
                selected: 1,
                served: 1,
                last_agent: 2,
                cursor_seq: u64::MAX,
                full: false,
            }
        );
        assert_eq!(serve(2, 1), Stop);
        assert_eq!(serve(1, 1), Skip);
        assert_eq!(
            serve(1, 0),
            Take {
                selected: 2,
                served: 1,
                last_agent: 2,
                cursor_seq: u64::MAX,
                full: true,
            }
        );
    }
}
