//! Checkpoint logistics after the host selects the profile and war. Bind
//! the paid registry, progress and ordered pool keys to the same snapshot.
//! Edits are positional. Each one clears both deliveries and sets the index
//! and streak, leaving receipts and roots untouched. Null edits mean no
//! rollover, distinct from advancing an empty table. Only explicit rollover
//! returns progress. Keep byte checks, physical settlement, identity checks,
//! publication and the ordinary war path with their existing owners.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pool {
    index: u32,
    streak: u32,
    attack: u64,
    defense: u64,
    upkeep: u64,
    threshold: u64,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Due {
    active: bool,
    declared: u64,
    now: u64,
    #[serde(deserialize_with = "Option::deserialize")]
    open: Option<u64>,
    #[serde(deserialize_with = "Option::deserialize")]
    pending: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    DefenderHoldsStatusQuo,
    AttackerWinsControl,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    // Missing instance only. The host deduplicates exact member IDs and
    // supplies the UTF-8 byte length after trimming the original objective.
    Fallback {
        participants: u64,
        objective_bytes: u64,
        intensity: u32,
    },
    Rollover {
        active: bool,
        open: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        pending: Option<u64>,
        until: u64,
        pools: Vec<Pool>,
    },
    Record {
        active: bool,
        pools: Vec<Pool>,
    },
    // Null due means an explicit conclusion without a prior rollover.
    Resolve {
        #[serde(deserialize_with = "Option::deserialize")]
        due: Option<Due>,
        #[serde(deserialize_with = "Option::deserialize")]
        prior: Option<Outcome>,
        required: u32,
        pools: Vec<Pool>,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Edit {
    index: u32,
    streak: u32,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    SupplyStarvedStreakBroken,
    DefenderHeldStreakBroken,
    AttackerControlSustained,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    NoInstance,
    Initialize {
        use_objective: bool,
        intensity: u32,
        required: u32,
        upkeep: u64,
        threshold: u64,
    },
    TooManyPools,
    AlreadyConcluded,
    Rolled {
        open: u64,
        pending: Option<u64>,
        edits: Option<Vec<Edit>>,
    },
    Recorded {
        statuses: Vec<Status>,
        edits: Vec<Edit>,
    },
    Resolved {
        outcome: Outcome,
        // Some closes the instance and sets tenure_transferred. None
        // preserves the stored result, activity and tenure flags verbatim.
        transfer: Option<bool>,
        edits: Option<Vec<Edit>>,
    },
}

impl Pool {
    fn clear(&mut self, count: u64) {
        self.index = self.index.saturating_add(count.min(u32::MAX as u64) as u32);
        self.attack = 0;
        self.defense = 0;
    }

    fn record(&mut self) -> Status {
        let status = if self.attack < self.upkeep {
            self.streak = 0;
            Status::SupplyStarvedStreakBroken
        } else if self.attack <= self.defense.max(self.threshold) {
            self.streak = 0;
            Status::DefenderHeldStreakBroken
        } else {
            self.streak = self.streak.saturating_add(1);
            Status::AttackerControlSustained
        };
        self.clear(1);
        status
    }
}

fn skip(pools: &mut [Pool], count: u64) {
    if count > 0 {
        for pool in pools {
            pool.streak = 0;
            pool.clear(count);
        }
    }
}

fn edits(pools: &[Pool]) -> Vec<Edit> {
    pools
        .iter()
        .map(|pool| Edit {
            index: pool.index,
            streak: pool.streak,
        })
        .collect()
}

// All pools share a single pending tick. A gap before that tick clears
// deliveries *before* evaluation, just like an ordinary starvation window.
fn roll(
    pools: &mut [Pool],
    active: bool,
    open: u64,
    pending: Option<u64>,
    until: u64,
) -> (u64, Option<u64>, bool) {
    if !active {
        return (open, pending, false);
    }
    if pools.iter().any(|p| p.attack > 0 || p.defense > 0) {
        let tick = pending.unwrap_or(open).max(open);
        if tick >= until {
            return (open, Some(tick), false);
        }
        skip(pools, tick - open);
        for pool in &mut *pools {
            pool.record();
        }
        skip(pools, until - tick - 1);
        return (until, None, true);
    }
    skip(pools, until.saturating_sub(open));
    (open.max(until), None, until > open)
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;

    match input {
        Input::Fallback {
            participants,
            objective_bytes,
            intensity,
        } => {
            if !(1..=16).contains(&participants) {
                return NoInstance;
            }
            let intensity = intensity.max(1);
            Initialize {
                use_objective: (1..=64).contains(&objective_bytes),
                intensity,
                required: 1,
                upkeep: u64::from(intensity) * 12,
                threshold: 15,
            }
        }
        // These three paths do not inspect or validate the pool table.
        // The paid caller may omit it, even on oversized historical data.
        Input::Record { active: false, .. } => AlreadyConcluded,
        Input::Resolve {
            due: None,
            prior: Some(outcome),
            ..
        } => Resolved {
            outcome,
            transfer: None,
            edits: None,
        },
        Input::Rollover {
            active: false,
            open,
            pending,
            ..
        } => Rolled {
            open,
            pending,
            edits: None,
        },
        Input::Rollover { ref pools, .. }
        | Input::Record { ref pools, .. }
        | Input::Resolve { ref pools, .. }
            if pools.len() > 16 =>
        {
            TooManyPools
        }
        Input::Rollover {
            active,
            open,
            pending,
            until,
            mut pools,
        } => {
            let (open, pending, changed) = roll(&mut pools, active, open, pending, until);
            Rolled {
                open,
                pending,
                edits: changed.then(|| edits(&pools)),
            }
        }
        Input::Record { mut pools, .. } => Recorded {
            statuses: pools.iter_mut().map(Pool::record).collect(),
            edits: edits(&pools),
        },
        Input::Resolve {
            due,
            prior,
            required,
            mut pools,
        } => {
            let changes = due.and_then(|d| {
                let open = d.open.unwrap_or(d.declared);
                let until = d
                    .pending
                    .filter(|&tick| tick >= d.now)
                    .map(|tick| tick.saturating_add(1))
                    .unwrap_or_else(|| d.now.max(d.declared.saturating_add(1)));
                let (_, _, changed) = roll(&mut pools, d.active, open, d.pending, until);
                changed.then(|| edits(&pools))
            });
            if let Some(outcome) = prior {
                return Resolved {
                    outcome,
                    transfer: None,
                    edits: changes,
                };
            }
            let won = !pools.is_empty() && pools.iter().all(|p| p.streak >= required);
            Resolved {
                outcome: if won {
                    Outcome::AttackerWinsControl
                } else {
                    Outcome::DefenderHoldsStatusQuo
                },
                transfer: Some(won),
                edits: changes,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Decision::*;
    use super::Outcome::*;
    use super::{Decision, Due, Edit, Input, Outcome, Pool, Status, decide, roll};

    fn pool(attack: u64, defense: u64) -> Pool {
        Pool {
            attack,
            defense,
            index: 4,
            streak: 2,
            upkeep: 12,
            threshold: 15,
        }
    }

    fn due() -> Due {
        Due {
            active: true,
            declared: 7,
            now: 9,
            open: Some(9),
            pending: Some(9),
        }
    }

    fn resolve(due: Option<Due>, prior: Option<Outcome>, pools: Vec<Pool>) -> Decision {
        decide(Input::Resolve {
            due,
            prior,
            required: 3,
            pools,
        })
    }

    #[test]
    fn fallback_bounds_distinct_members_and_trims_before_byte_limit() {
        let init = |participants, objective_bytes| {
            decide(Input::Fallback {
                participants,
                objective_bytes,
                intensity: 0,
            })
        };
        assert_eq!(init(0, 1), NoInstance);
        assert_eq!(init(17, 1), NoInstance);
        for size in [0, 1, 64, 65] {
            assert_eq!(
                init(16, size),
                Initialize {
                    use_objective: size == 1 || size == 64,
                    intensity: 1,
                    required: 1,
                    upkeep: 12,
                    threshold: 15,
                }
            );
        }
    }

    #[test]
    fn starvation_precedes_ties_and_exact_upkeep_can_win() {
        let mut exact = pool(12, 0);
        exact.threshold = 11;
        let rows = vec![pool(11, 99), pool(15, 0), pool(17, 17), exact];
        let verdict = decide(Input::Record {
            active: true,
            pools: rows,
        });
        let edit = |streak| Edit { index: 5, streak };
        assert_eq!(
            verdict,
            Recorded {
                statuses: vec![
                    Status::SupplyStarvedStreakBroken,
                    Status::DefenderHeldStreakBroken,
                    Status::DefenderHeldStreakBroken,
                    Status::AttackerControlSustained,
                ],
                edits: vec![edit(0), edit(0), edit(0), edit(3)],
            }
        );
    }

    #[test]
    fn closed_record_and_oversized_projection_are_rejected() {
        let record = |active, n| {
            decide(Input::Record {
                active,
                pools: vec![pool(17, 0); n],
            })
        };
        assert_eq!(record(false, 1), AlreadyConcluded);
        assert_eq!(record(true, 17), TooManyPools);
        assert!(matches!(record(true, 16), Recorded { .. }));
    }

    #[test]
    fn inactive_keeps_progress_and_exclusive_boundary_defers_delivery() {
        let mut rows = [pool(0, 1)];
        assert_eq!(roll(&mut rows, false, 3, Some(1), 7), (3, Some(1), false));
        assert_eq!(roll(&mut rows, true, 3, Some(1), 3), (3, Some(3), false));
        assert_eq!(roll(&mut rows, true, 3, Some(8), 6), (3, Some(8), false));
        assert_eq!(rows[0].defense, 1);
        assert_eq!(roll(&mut rows, true, 3, None, 4), (4, None, true));
        assert_eq!(rows[0].streak, 0);
    }

    #[test]
    fn a_gap_on_either_side_breaks_the_streak() {
        for tick in [4, 5] {
            let mut rows = [pool(99, 0), pool(0, 0)];
            assert_eq!(roll(&mut rows, true, 4, Some(tick), 6), (6, None, true));
            for row in rows {
                assert_eq!((row.index, row.streak, row.attack), (6, 0, 0));
            }
        }
    }

    #[test]
    fn empty_table_advances_and_idle_progress_drops_stale_pending() {
        let mut rows = [pool(0, 0)];
        assert_eq!(roll(&mut rows, true, 4, Some(8), 3), (4, None, false));
        assert_eq!(
            decide(Input::Rollover {
                active: true,
                open: 4,
                pending: Some(9),
                until: 7,
                pools: vec![],
            }),
            Rolled {
                open: 7,
                pending: None,
                edits: Some(vec![]),
            }
        );
    }

    #[test]
    fn terminal_reads_do_not_revalidate_oversized_historical_pools() {
        let rows = vec![pool(0, 0); 17];
        assert_eq!(
            decide(Input::Record {
                active: false,
                pools: rows.clone(),
            }),
            AlreadyConcluded
        );
        let prior = Some(AttackerWinsControl);
        assert_eq!(
            resolve(None, prior, rows.clone()),
            Resolved {
                outcome: AttackerWinsControl,
                transfer: None,
                edits: None,
            }
        );
        assert_eq!(resolve(Some(due()), prior, rows.clone()), TooManyPools);
        assert_eq!(
            decide(Input::Rollover {
                active: false,
                open: 1,
                pending: Some(2),
                until: 3,
                pools: rows,
            }),
            Rolled {
                open: 1,
                pending: Some(2),
                edits: None,
            }
        );
    }

    #[test]
    fn long_skips_and_control_counters_saturate() {
        let mut rows = [pool(0, 0)];
        roll(&mut rows, true, 1, None, u64::MAX);
        assert_eq!(rows[0].index, u32::MAX);
        rows[0].streak = u32::MAX;
        rows[0].attack = 20;
        rows[0].record();
        assert_eq!((rows[0].index, rows[0].streak), (u32::MAX, u32::MAX));
    }

    #[test]
    fn settlement_includes_current_delivery_and_requires_every_checkpoint() {
        let row = pool(16, 0);
        assert_eq!(
            resolve(Some(due()), None, vec![row]),
            Resolved {
                outcome: AttackerWinsControl,
                transfer: Some(true),
                edits: Some(vec![Edit { index: 5, streak: 3 }]),
            }
        );
        for rows in [vec![], vec![row, pool(15, 0)]] {
            assert!(matches!(
                resolve(Some(due()), None, rows),
                Resolved {
                    outcome: DefenderHoldsStatusQuo,
                    transfer: Some(false),
                    ..
                }
            ));
        }
    }

    #[test]
    fn existing_resolution_is_preserved_even_when_due_rolls_the_table() {
        let row = pool(16, 0);
        for clock in [None, Some(due())] {
            assert_eq!(
                resolve(clock, Some(DefenderHoldsStatusQuo), vec![row]),
                Resolved {
                    outcome: DefenderHoldsStatusQuo,
                    transfer: None,
                    edits: clock.map(|_| vec![Edit { index: 5, streak: 3 }]),
                }
            );
        }
    }
}
