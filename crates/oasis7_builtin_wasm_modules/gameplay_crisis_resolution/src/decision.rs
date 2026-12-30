//! Resolve one crisis against the latest paid row. Tick-tail timeout and
//! any reward are separate consumers and must observe the resulting event.
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Crisis {
    active: bool,
    expires_at: u64,
    severity: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Read {
    Resolver(bool),
    Key(String),
    Crisis(Option<Crisis>),
    Strategy(String),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    now: u64,
    success: bool,
    reads: Vec<Read>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidPrefix,
    ReadResolver,
    MissingAgent,
    ReadKey,
    MissingKey,
    ReadCrisis {
        crisis_id: String,
    },
    Unknown,
    Inactive,
    Expired {
        expires_at: u64,
    },
    ReadStrategy,
    MissingStrategy,
    Resolve {
        crisis_id: String,
        strategy: String,
        impact: i64,
    },
}

fn evaluate(now: u64, success: bool, reads: &mut std::vec::IntoIter<Read>) -> Decision {
    match reads.next() {
        None => return Decision::ReadResolver,
        Some(Read::Resolver(false)) => return Decision::MissingAgent,
        Some(Read::Resolver(true)) => {}
        _ => return Decision::InvalidPrefix,
    }
    let key = match reads.next() {
        None => return Decision::ReadKey,
        Some(Read::Key(raw)) => raw.trim().to_owned(),
        _ => return Decision::InvalidPrefix,
    };
    if key.is_empty() {
        return Decision::MissingKey;
    }
    let row = match reads.next() {
        None => return Decision::ReadCrisis { crisis_id: key },
        Some(Read::Crisis(None)) => return Decision::Unknown,
        Some(Read::Crisis(Some(row))) => row,
        _ => return Decision::InvalidPrefix,
    };
    if !row.active {
        return Decision::Inactive;
    }
    if now > row.expires_at {
        return Decision::Expired {
            expires_at: row.expires_at,
        };
    }
    let strategy = match reads.next() {
        None => return Decision::ReadStrategy,
        Some(Read::Strategy(raw)) => raw.trim().to_owned(),
        _ => return Decision::InvalidPrefix,
    };
    if strategy.is_empty() {
        return Decision::MissingStrategy;
    }
    let impact = i64::from(row.severity.max(1)).saturating_mul(10);
    Decision::Resolve {
        crisis_id: key,
        strategy,
        impact: if success { impact } else { -impact },
    }
}

pub fn decide(input: Input) -> Decision {
    let mut reads = input.reads.into_iter();
    let result = evaluate(input.now, input.success, &mut reads);
    if reads.next().is_some() {
        return Decision::InvalidPrefix;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::{Crisis, Decision, Input, Read, decide};

    fn sample(now: u64, active: bool, severity: u32) -> Input {
        Input {
            now,
            success: false,
            reads: vec![
                Read::Resolver(true),
                Read::Key(" c ".into()),
                Read::Crisis(Some(Crisis {
                    active,
                    severity,
                    expires_at: 7,
                })),
            ],
        }
    }

    #[test]
    fn latest_status_precedes_expiry_and_strategy() {
        assert_eq!(decide(sample(8, false, 1)), Decision::Inactive);
        assert_eq!(decide(sample(8, true, 1)), Decision::Expired { expires_at: 7 });
        assert_eq!(decide(sample(7, true, 1)), Decision::ReadStrategy);
        let mut late = sample(8, true, 1);
        late.reads.push(Read::Strategy("x".into()));
        assert_eq!(decide(late), Decision::InvalidPrefix);
    }

    #[test]
    fn blank_key_stops_before_lookup() {
        let mut request = sample(1, true, 1);
        request.reads = vec![Read::Resolver(true), Read::Key("  ".into())];
        assert_eq!(decide(request), Decision::MissingKey);
        let mut request = sample(1, true, 1);
        request.reads.push(Read::Strategy(" ".into()));
        assert_eq!(decide(request), Decision::MissingStrategy);
    }

    #[test]
    fn deadline_is_inclusive_and_failure_reverses_the_impact() {
        for (success, severity, impact) in [(false, 0, -10), (true, u32::MAX, 42_949_672_950)] {
            let mut request = sample(7, true, severity);
            request.success = success;
            request.reads.push(Read::Strategy(" cool ".into()));
            assert_eq!(
                decide(request),
                Decision::Resolve {
                    crisis_id: "c".into(),
                    strategy: "cool".into(),
                    impact,
                }
            );
        }
    }
}
