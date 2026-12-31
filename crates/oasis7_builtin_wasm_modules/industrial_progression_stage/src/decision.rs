//! Evaluate one paid history at a time. Stop reading IDs at the first
//! stable line, but keep counting active jobs with the caller's arithmetic.
//! The caller selects the factory overlay and owns attribution and writes.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Bootstrap,
    ScaleOut,
    Governance,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Refresh {
    current: Stage,
    now: u64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Line {
        same_recipe_repeat_count: u32,
        #[serde(deserialize_with = "Option::deserialize")]
        snapshot_recipe_id: Option<String>,
        #[serde(deserialize_with = "Option::deserialize")]
        last_completed_recipe_id: Option<String>,
    },
    /// A personal query supplies its current-line result, owner jobs,
    /// zero transits and null refresh. It never updates world progress.
    Stage {
        stable: bool,
        completed_jobs: u64,
        completed_material_transits: u64,
        electricity_tax_bps: u16,
        data_tax_bps: u16,
        #[serde(deserialize_with = "Option::deserialize")]
        refresh: Option<Refresh>,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Line {
        stable: bool,
    },
    Stage {
        stage: Stage,
        updated_at: Option<u64>,
    },
}

pub fn decide(input: Input) -> Decision {
    match input {
        Input::Line {
            same_recipe_repeat_count,
            snapshot_recipe_id,
            last_completed_recipe_id,
        } => {
            let stable = same_recipe_repeat_count >= 3
                && snapshot_recipe_id
                    .zip(last_completed_recipe_id)
                    .is_some_and(|(snapshot, last)| {
                        !snapshot.trim().is_empty() && !last.trim().is_empty() && snapshot == last
                    });
            Decision::Line { stable }
        }
        Input::Stage {
            stable,
            completed_jobs,
            completed_material_transits,
            electricity_tax_bps,
            data_tax_bps,
            refresh,
        } => {
            let governed = electricity_tax_bps > 0 || data_tax_bps > 0;
            let stage = if !stable {
                Stage::Bootstrap
            } else if governed && (completed_jobs >= 6 || completed_material_transits >= 3) {
                Stage::Governance
            } else {
                Stage::ScaleOut
            };
            let updated_at = refresh.filter(|r| r.current != stage).map(|r| r.now);
            Decision::Stage { stage, updated_at }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Stage::{Bootstrap, Governance, ScaleOut};
    use super::{Decision, Input, Refresh, Stage, decide};

    fn line(count: u32, snapshot: Option<&str>, last: Option<&str>) -> Decision {
        decide(Input::Line {
            same_recipe_repeat_count: count,
            snapshot_recipe_id: snapshot.map(String::from),
            last_completed_recipe_id: last.map(String::from),
        })
    }

    #[test]
    fn third_repeat_needs_both_recipe_ids() {
        let id = Some("smelt");
        let no = Decision::Line { stable: false };
        assert_eq!(line(2, id, id), no);
        assert_eq!(line(3, None, id), no);
        assert_eq!(line(3, id, None), no);
        assert_eq!(line(3, id, id), Decision::Line { stable: true });
    }

    #[test]
    fn trim_only_detects_blank_ids() {
        let no = Decision::Line { stable: false };
        for id in ["", " \t", "\u{3000}"] {
            assert_eq!(line(4, Some(id), Some(id)), no);
        }
        let padded = Some(" Fe ");
        assert_eq!(line(4, padded, Some("Fe")), no);
        assert_eq!(line(4, padded, Some(" fe ")), no);
        assert_eq!(line(4, padded, padded), Decision::Line { stable: true });
    }

    fn stage(
        stable: bool,
        jobs: u64,
        transits: u64,
        taxes: (u16, u16),
        current: Option<Stage>,
    ) -> Decision {
        decide(Input::Stage {
            stable,
            completed_jobs: jobs,
            completed_material_transits: transits,
            electricity_tax_bps: taxes.0,
            data_tax_bps: taxes.1,
            refresh: current.map(|current| Refresh { current, now: 42 }),
        })
    }

    fn result(stage: Stage, updated_at: Option<u64>) -> Decision {
        Decision::Stage { stage, updated_at }
    }

    #[test]
    fn losing_the_line_overrides_both_counters() {
        let next = stage(false, u64::MAX, u64::MAX, (1, 1), Some(Governance));
        assert_eq!(next, result(Bootstrap, Some(42)));
    }

    #[test]
    fn either_tax_and_either_threshold_suffice() {
        let old = Some(Bootstrap);
        for rates in [(0, 1), (1, 0)] {
            let promoted = result(Governance, Some(42));
            assert_eq!(stage(true, 6, 0, rates, old), promoted);
            assert_eq!(stage(true, 0, 3, rates, old), promoted);
            let below = stage(true, 5, 2, rates, old);
            assert_eq!(below, result(ScaleOut, Some(42)));
        }
    }

    #[test]
    fn disabling_both_taxes_allows_demotion() {
        let next = stage(true, 6, 3, (0, 0), Some(Governance));
        assert_eq!(next, result(ScaleOut, Some(42)));
    }

    #[test]
    fn unchanged_stage_and_read_only_queries_do_not_set_a_timestamp() {
        let current = stage(true, 6, 0, (1, 0), Some(Governance));
        let query = stage(true, 6, 0, (0, 1), None);
        assert_eq!(current, result(Governance, None));
        assert_eq!(query, current);
    }
}
