//! Pin one clock and paid snapshot. Build the ordered set of embedded obligation
//! IDs from Include. For each window compare both complete key streams against
//! that set, then read services and coverage by eligible ID. Start sums and
//! distinct sets anew per window. Only Valid is success, even for false.
use serde::{Deserialize, Serialize};

// Three little-endian limbs cover 4096 i64 values and travel losslessly in JSON.
type Wide = [u32; 3];

fn value([lo, mid, hi]: Wide) -> i128 {
    i128::from(lo) | (i128::from(mid) << 32) | (i128::from(hi) << 64)
}

fn wide(n: i128) -> Wide {
    [n as u32, (n >> 32) as u32, (n >> 64) as u32]
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    // Region ID, budget lineage, source reference, in that order.
    Header { texts: [String; 3], count: u64 },
    Fresh { last: u64, now: u64 },
    Service {
        region: String,
        candidate: String,
        registered: u64,
        first: u64,
    },
    RegistryEnd { count: u64 },
    Window {
        first: u64,
        index: u64,
        start: u64,
    },
    // Equal block boundaries, including any unmatched tail. Finish obligation
    // IDs before coverage keys. Never compare a prefix as a complete stream.
    Keys {
        expected: Vec<String>,
        actual: Vec<String>,
    },
    Root { text: String },
    Coverage {
        total: Wide,
        missing: Wide,
        rate: i64,
        normal: i64,
    },
    End {
        index: u64,
        total: Wide,
        missing: Wide,
        controllers: u32,
        affected: u32,
        places: u32,
        recovered: bool,
        require_shortage: bool,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidEvidence,
    EvidenceStale,
    NumericOverflow,
    InvalidStep,
    ReadLast,
    ScanServices,
    Include,
    Skip,
    NextWindow { recovered: bool },
    CompareKeys,
    KeysMatch,
    ReadCoverage,
    // Insert this controller into all. On affected also insert the controller
    // and location into their respective distinct affected sets.
    Accumulate { total: Wide, missing: Wide, affected: bool },
    Valid { recovered: bool },
}

fn valid(s: &str) -> bool {
    (1..=128).contains(&s.len())
}

pub fn decide(input: Input) -> Decision {
    use self::{Decision::*, Input as I};
    match input {
        I::Header { texts, .. } if !texts.iter().all(|s| valid(s)) => InvalidEvidence,
        I::Header { count: 3, .. } => ReadLast,
        I::Header { .. } => EvidenceStale,
        I::Fresh { last, now } => match last.checked_add(60) {
            Some(end) if end <= now && now - end <= 60 => ScanServices,
            _ => EvidenceStale,
        },
        I::Service {
            region,
            candidate,
            registered,
            first,
        } if region == candidate && registered.checked_add(600).is_some_and(|t| t <= first) => {
            Include
        }
        I::Service { .. } => Skip,
        I::RegistryEnd { count: 1..=4096 } => NextWindow { recovered: true },
        I::RegistryEnd { .. } => InvalidEvidence,
        I::Window { first, index, start } => {
            if index > 2 {
                return InvalidStep;
            }
            if !start.is_multiple_of(60) {
                return InvalidEvidence;
            }
            match first.checked_add(index * 60) {
                None => NumericOverflow,
                Some(t) if start == t => CompareKeys,
                _ => InvalidEvidence,
            }
        }
        I::Keys { expected, actual } if expected == actual => KeysMatch,
        I::Keys { .. } => InvalidEvidence,
        I::Root { text } if valid(&text) => ReadCoverage,
        I::Root { .. } => InvalidEvidence,
        I::Coverage {
            total,
            missing,
            rate,
            normal,
        } => {
            if normal < 0 {
                return InvalidEvidence;
            }
            let Some(required) = rate.checked_mul(10) else {
                return NumericOverflow;
            };
            if normal > required {
                return InvalidEvidence;
            }
            let sum = value(total) + i128::from(required);
            if sum > i128::from(i64::MAX) * 4096 || value(missing) > value(total) {
                return InvalidStep;
            }
            Accumulate {
                total: wide(sum),
                missing: wide(value(missing) + i128::from(required - normal)),
                affected: normal < required,
            }
        }
        I::End {
            index,
            total,
            missing,
            controllers,
            affected,
            places,
            recovered,
            require_shortage,
        } => {
            let (total, missing) = (value(total), value(missing));
            if index > 2 || controllers > 4096 || affected > controllers || missing > total {
                return InvalidStep;
            }
            if total == 0
                || require_shortage
                    && (missing * 100 < total * 30
                        || affected < 3
                        || places < 2
                        || affected * 100 < controllers * 30)
            {
                return InvalidEvidence;
            }
            let recovered = recovered && missing * 100 < total * 10;
            if index == 2 {
                Valid { recovered }
            } else {
                NextWindow { recovered }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision, Decision::*, Input as I, decide, value, wide};
    use serde_json::{Value, json};

    fn run(v: Value) -> Decision {
        decide(serde_json::from_value(v).unwrap())
    }

    #[test]
    fn freshness_is_inclusive_and_overflow_is_stale() {
        let at = |last, now| decide(I::Fresh { last, now });
        assert_eq!(at(60, 119), EvidenceStale);
        assert_eq!(at(60, 120), ScanServices);
        assert_eq!(at(60, 180), ScanServices);
        assert_eq!(at(60, 181), EvidenceStale);
        assert_eq!(at(u64::MAX, u64::MAX), EvidenceStale);
    }

    #[test]
    fn deduplicated_registry_bounds() {
        let end = |count| decide(I::RegistryEnd { count });
        assert_eq!(end(0), InvalidEvidence);
        assert_eq!(end(4096), NextWindow { recovered: true });
        assert_eq!(end(4097), InvalidEvidence);
    }

    #[test]
    fn negative_coverage_precedes_overflow_and_totals_are_wide() {
        let step = |normal: i64| {
            run(json!({"kind":"coverage","total":[0,0,0],"missing":[0,0,0],
                "rate":i64::MAX,"normal":normal}))
        };
        assert_eq!(step(-1), InvalidEvidence);
        assert_eq!(step(0), NumericOverflow);
        let n = i128::from(i64::MAX) * 4096;
        assert_eq!(value(wide(n)), n);
    }

    fn end(index: u64, missing: u32, affected: u32, shortage: bool) -> Decision {
        run(json!({"kind":"end","index":index,"total":[100,0,0],"missing":[missing,0,0],
            "controllers":10,"affected":affected,"places":2,
            "recovered":true,"require_shortage":shortage}))
    }

    #[test]
    fn shortage_requires_both_percentages_and_distinct_controllers() {
        assert_eq!(end(0, 29, 3, true), InvalidEvidence);
        assert_eq!(end(0, 30, 2, true), InvalidEvidence);
        assert_eq!(end(0, 30, 3, true), NextWindow { recovered: false });
    }

    #[test]
    fn registration_accepts_nonrecovery_and_still_reads_later_windows() {
        assert_eq!(end(0, 10, 3, false), NextWindow { recovered: false });
        assert_eq!(end(2, 10, 3, false), Valid { recovered: false });
        assert_eq!(end(2, 9, 3, false), Valid { recovered: true });
    }

    #[test]
    fn exact_service_age_and_key_streams() {
        let service = |registered| decide(I::Service {
            region: "a".into(),
            candidate: "a".into(),
            first: 660,
            registered,
        });
        assert_eq!(service(60), Include);
        assert_eq!(service(61), Skip);
        assert_eq!(service(u64::MAX), Skip);
        let compare = |actual| decide(I::Keys { expected: vec!["a".into()], actual });
        assert_eq!(compare(vec!["a".into()]), KeysMatch);
        assert_eq!(compare(vec!["a".into(), "b".into()]), InvalidEvidence);
    }

    #[test]
    fn later_windows_cannot_reverse_or_short_circuit_nonrecovery() {
        assert_eq!(
            run(json!({"kind":"end","index":2,"total":[100,0,0],"missing":[0,0,0],
                "controllers":1,"affected":0,"places":0,
                "recovered":false,"require_shortage":false})),
            Valid { recovered: false }
        );
        assert_eq!(decide(I::Window { first: 60, index: 2, start: 240 }), InvalidEvidence);
    }
}
