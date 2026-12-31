//! Explicit grants have an admission phase. Already accepted events,
//! including M5 rewards, use only the latest-row projection. The host
//! keeps event identity, time, the other tracks and atomic installation.
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Read {
    Operator(bool),
    Target(bool),
    Track(String),
    Achievement(String),
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Grant {
        points: i64,
        has_achievement: bool,
        reads: Vec<Read>,
    },
    Apply {
        track: String,
        points: i64,
        #[serde(deserialize_with = "Option::deserialize")]
        achievement: Option<String>,
        track_points: i64,
        total_points: i64,
        #[serde(deserialize_with = "Option::deserialize")]
        tiers: Option<Vec<String>>,
        achievements: Vec<String>,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidPrefix,
    ReadOperator,
    MissingOperator,
    ReadTarget,
    MissingTarget,
    ReadTrack,
    EmptyTrack,
    ZeroPoints,
    ReadAchievement,
    EmptyAchievement,
    Grant {
        track: String,
        achievement: Option<String>,
    },
    Updated {
        track_points: i64,
        total_points: i64,
        tiers: Option<Vec<String>>,
        achievements: Vec<String>,
    },
}

fn admit(points: i64, has_achievement: bool, reads: &mut std::vec::IntoIter<Read>) -> Decision {
    match reads.next() {
        None => return Decision::ReadOperator,
        Some(Read::Operator(false)) => return Decision::MissingOperator,
        Some(Read::Operator(true)) => {}
        _ => return Decision::InvalidPrefix,
    }
    match reads.next() {
        None => return Decision::ReadTarget,
        Some(Read::Target(false)) => return Decision::MissingTarget,
        Some(Read::Target(true)) => {}
        _ => return Decision::InvalidPrefix,
    }
    let track = match reads.next() {
        None => return Decision::ReadTrack,
        Some(Read::Track(text)) => text.trim().to_owned(),
        _ => return Decision::InvalidPrefix,
    };
    if track.is_empty() {
        return Decision::EmptyTrack;
    }
    if points == 0 {
        return Decision::ZeroPoints;
    }
    let achievement = if has_achievement {
        match reads.next() {
            None => return Decision::ReadAchievement,
            Some(Read::Achievement(text)) if text.trim().is_empty() => {
                return Decision::EmptyAchievement;
            }
            Some(Read::Achievement(text)) => Some(text.trim().into()),
            _ => return Decision::InvalidPrefix,
        }
    } else {
        None
    };
    Decision::Grant { track, achievement }
}

pub fn decide(input: Input) -> Decision {
    match input {
        Input::Grant {
            points,
            has_achievement,
            reads,
        } => {
            let mut reads = reads.into_iter();
            let result = admit(points, has_achievement, &mut reads);
            if reads.next().is_some() {
                return Decision::InvalidPrefix;
            }
            result
        }
        Input::Apply {
            track,
            points,
            achievement,
            track_points,
            total_points,
            mut tiers,
            mut achievements,
        } => {
            let next = track_points.saturating_add(points);
            if let Some(id) = achievement {
                achievements.push(id);
            }
            for (tier, threshold) in [("bronze", 20), ("silver", 50), ("gold", 100)] {
                if next >= threshold {
                    tiers.get_or_insert_with(Vec::new).push(tier.into());
                    achievements.push(format!("tier.{track}.{tier}"));
                }
            }
            if let Some(values) = &mut tiers {
                values.sort_unstable();
                values.dedup();
            }
            achievements.sort_unstable();
            achievements.dedup();
            Decision::Updated {
                track_points: next,
                total_points: total_points.saturating_add(points),
                tiers,
                achievements,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Read::{Achievement, Operator, Target, Track};
    use super::{Decision, Input, decide};

    #[test]
    fn explicit_grant_validates_in_order_and_permits_negative_points() {
        let grant = |points, reads| {
            decide(Input::Grant {
                points,
                has_achievement: true,
                reads,
            })
        };
        assert_eq!(grant(0, vec![Operator(true)]), Decision::ReadTarget);
        let mut reads = vec![Operator(true), Target(true), Track("  ".into())];
        assert_eq!(grant(0, reads), Decision::EmptyTrack);
        reads = vec![Operator(true), Target(true), Track("x".into())];
        assert_eq!(grant(0, reads), Decision::ZeroPoints);
        assert_eq!(
            grant(-1, vec![
                Operator(true),
                Target(true),
                Track(" x ".into()),
                Achievement(" a ".into()),
            ]),
            Decision::Grant {
                track: "x".into(),
                achievement: Some("a".into()),
            }
        );
    }

    #[test]
    fn losses_do_not_revoke_tiers_or_duplicate_achievements() {
        let input = Input::Apply {
            track: "x".into(),
            points: -85,
            achievement: Some("a".into()),
            track_points: 100,
            total_points: i64::MIN,
            tiers: Some(vec!["gold".into(), "gold".into()]),
            achievements: vec!["a".into()],
        };
        assert_eq!(
            decide(input),
            Decision::Updated {
                track_points: 15,
                total_points: i64::MIN,
                tiers: Some(vec!["gold".into()]),
                achievements: vec!["a".into()],
            }
        );
    }

    #[test]
    fn thresholds_depend_on_the_track_and_keep_absent_keys_absent() {
        for (points, count) in [(19, 0), (20, 1), (50, 2), (100, 3), (i64::MAX, 3)] {
            let input = Input::Apply {
                track: "x".into(),
                points,
                achievement: None,
                track_points: 0,
                total_points: i64::MAX,
                tiers: None,
                achievements: vec![],
            };
            let Decision::Updated {
                total_points,
                tiers,
                achievements,
                ..
            } = decide(input) else {
                panic!("expected progress");
            };
            assert_eq!(total_points, i64::MAX);
            assert_eq!(tiers.is_none(), count == 0);
            assert_eq!(tiers.unwrap_or_default().len(), count);
            assert_eq!(achievements.len(), count);
        }
    }
}
