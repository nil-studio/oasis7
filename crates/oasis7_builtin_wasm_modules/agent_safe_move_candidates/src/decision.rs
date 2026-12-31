//! Candidate projection only, after the original proposal or reevaluation
//! checks. Bind the same signed waypoints, generation and policy throughout.
//! Run outside the observed world's registry. Never exempt this guest from
//! the original module checks. The host binds scope, text, digests and expiry,
//! verifies confirmation and controls all movement and scheduler effects.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Point {
    x_cm: i64,
    y_cm: i64,
    z_cm: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    // Null for the initial proposal, otherwise the already advanced generation.
    #[serde(deserialize_with = "Option::deserialize")]
    generation: Option<u64>,
    instances_present: bool,
    // Null exactly when the instance check short-circuited the registry read.
    #[serde(deserialize_with = "Option::deserialize")]
    active_present: Option<bool>,
    waypoints: Vec<Point>,
    // Ordered lookup results, including duplicates. Never send the policy list.
    forbidden: Vec<bool>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Candidate {
    candidate_id: String,
    to: Point,
    maximum_effects: u8,
    cost_upper_bound: u64,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidInput,
    ReadForbidden {
        index: usize,
        location: String,
    },
    Finish {
        state: &'static str,
        blocker: Option<&'static str>,
        candidates: Vec<Candidate>,
    },
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;

    // Both the original waypoint list and generation are bounded by the
    // service contract. Invalid continuations are not business outcomes.
    if !(1..=8).contains(&input.waypoints.len())
        || input.generation.is_some_and(|g| !(1..=8).contains(&g))
        || input.forbidden.len() > input.waypoints.len()
        || input.instances_present != input.active_present.is_none()
    {
        return InvalidInput;
    }
    if input.instances_present || input.active_present == Some(true) {
        if !input.forbidden.is_empty() {
            return InvalidInput;
        }
        return Finish {
            state: "evaluation_unavailable",
            blocker: Some("module_evaluation_unavailable"),
            candidates: Vec::new(),
        };
    }

    let mut candidates = Vec::<Candidate>::new();
    for (index, to) in input.waypoints.into_iter().enumerate() {
        let Some(&blocked) = input.forbidden.get(index) else {
            return ReadForbidden {
                index,
                location: format!("{}:{}:{}", to.x_cm, to.y_cm, to.z_cm),
            };
        };
        if blocked || candidates.iter().any(|c| c.to == to) {
            continue;
        }
        let n = candidates.len() + 1;
        let candidate_id = match input.generation {
            None => format!("endpoint-{n}"),
            Some(g) => format!("generation-{g}-endpoint-{n}"),
        };
        candidates.push(Candidate {
            candidate_id,
            to,
            maximum_effects: 1,
            cost_upper_bound: 0,
        });
    }
    Finish {
        state: if candidates.is_empty() {
            "no_safe_alternative"
        } else {
            "awaiting_confirmation"
        },
        blocker: None,
        candidates,
    }
}

#[cfg(test)]
mod tests {
    use super::{Candidate, Decision::*, Input, Point, decide};

    const A: Point = Point {
        x_cm: -1,
        y_cm: 0,
        z_cm: 3,
    };
    const B: Point = Point { z_cm: 4, ..A };

    fn request(waypoints: Vec<Point>, forbidden: Vec<bool>) -> Input {
        Input {
            generation: None,
            instances_present: false,
            active_present: Some(false),
            waypoints,
            forbidden,
        }
    }

    fn candidate(id: &str, to: Point) -> Candidate {
        Candidate {
            candidate_id: id.into(),
            to,
            maximum_effects: 1,
            cost_upper_bound: 0,
        }
    }

    #[test]
    fn either_module_source_blocks_before_policy_reads() {
        for (instances, active) in [(true, None), (false, Some(true))] {
            let mut input = request(vec![A], vec![]);
            input.instances_present = instances;
            input.active_present = active;
            let expected = Finish {
                state: "evaluation_unavailable",
                blocker: Some("module_evaluation_unavailable"),
                candidates: vec![],
            };
            assert_eq!(decide(input), expected);
        }
    }

    #[test]
    fn duplicate_still_requires_its_own_lookup() {
        let input = request(vec![A, A], vec![false]);
        let expected = ReadForbidden {
            index: 1,
            location: "-1:0:3".into(),
        };
        assert_eq!(decide(input), expected);
    }

    #[test]
    fn location_uses_full_signed_centimeters() {
        let p = Point {
            x_cm: i64::MIN,
            y_cm: i64::MAX,
            z_cm: 0,
        };
        let expected = ReadForbidden {
            index: 0,
            location: "-9223372036854775808:9223372036854775807:0".into(),
        };
        assert_eq!(decide(request(vec![p], vec![])), expected);
    }

    #[test]
    fn first_occurrence_order_and_dense_initial_ids() {
        let blocked = Point { x_cm: 0, ..A };
        let input = request(vec![B, blocked, B, A], vec![false, true, false, false]);
        let expected = Finish {
            state: "awaiting_confirmation",
            blocker: None,
            candidates: vec![candidate("endpoint-1", B), candidate("endpoint-2", A)],
        };
        assert_eq!(decide(input), expected);
    }

    #[test]
    fn reevaluation_uses_advanced_generation_and_restarts_numbering() {
        let mut input = request(vec![A, B], vec![true, false]);
        input.generation = Some(8);
        let expected = Finish {
            state: "awaiting_confirmation",
            blocker: None,
            candidates: vec![candidate("generation-8-endpoint-1", B)],
        };
        assert_eq!(decide(input), expected);
    }

    #[test]
    fn all_forbidden_is_distinct_from_unavailable() {
        let input = request(vec![A; 8], vec![true; 8]);
        let expected = Finish {
            state: "no_safe_alternative",
            blocker: None,
            candidates: vec![],
        };
        assert_eq!(decide(input), expected);
    }

    #[test]
    fn invalid_continuations_cannot_publish_candidates() {
        let extra = request(vec![A], vec![false, false]);
        assert_eq!(decide(extra), InvalidInput);
        let mut skipped = request(vec![A], vec![]);
        skipped.active_present = None;
        assert_eq!(decide(skipped), InvalidInput);
        let mut early = request(vec![A], vec![false]);
        early.active_present = Some(true);
        assert_eq!(decide(early), InvalidInput);
        let mut late = request(vec![A], vec![]);
        late.generation = Some(9);
        assert_eq!(decide(late), InvalidInput);
        assert_eq!(decide(request(vec![A; 9], vec![])), InvalidInput);
    }
}
