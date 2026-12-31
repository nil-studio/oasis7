//! Allocate a frozen emergency batch. The host verifies provider authority,
//! evidence, ledger freshness and pool conservation, then atomically reserves
//! the returned amounts. Never partition one batch across invocations.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Need {
    pub need_id: String,
    pub interval_start: u64,
    pub public_critical: bool,
    pub controller_id: String,
    pub obligation_id: String,
    pub demand: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    pub available: i64,
    pub needs: Vec<Need>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Allocate { amounts: BTreeMap<String, i64> },
    NumericOverflow,
    InvalidSnapshot,
}

pub fn decide(input: Input) -> Decision {
    let mut seen = BTreeSet::new();
    let mut groups = BTreeMap::<_, BTreeMap<&str, Vec<&Need>>>::new();
    for need in &input.needs {
        // Freeze already clamps deficits at zero. Do not let a fabricated
        // negative deficit cancel another need of the same controller.
        if need.demand < 0 || !seen.insert(&need.need_id) {
            return Decision::InvalidSnapshot;
        }
        groups
            .entry((need.interval_start, !need.public_critical))
            .or_default()
            .entry(&need.controller_id)
            .or_default()
            .push(need);
    }

    let mut remaining = input.available;
    let mut amounts = BTreeMap::new();
    for controllers in groups.into_values() {
        if remaining < 0 {
            return Decision::NumericOverflow;
        }
        let mut shares = Vec::with_capacity(controllers.len());
        let mut total = 0i128;
        for (id, needs) in controllers {
            let Some(demand) = needs
                .iter()
                .try_fold(0i64, |sum, n| sum.checked_add(n.demand))
            else {
                return Decision::NumericOverflow;
            };
            total += i128::from(demand);
            shares.push((id, needs, demand, 0i128));
        }
        // Hamilton apportionment. Each controller receives one share before
        // its obligations compete, regardless of the number of requests.
        let budget = total.min(i128::from(remaining));
        let mut extras = budget;
        if total != 0 {
            for (_, _, units, fraction) in &mut shares {
                // Both factors fit nonnegative i64. The floor cannot exceed demand.
                let product = i128::from(*units) * budget;
                *units = (product / total) as i64;
                *fraction = product % total;
                extras -= i128::from(*units);
            }
        }
        shares.sort_unstable_by(|a, b| b.3.cmp(&a.3).then(a.0.cmp(b.0)));
        for (_, mut needs, mut units, _) in shares {
            if extras > 0 {
                units += 1;
                extras -= 1;
            }
            remaining -= units;
            // The native stable obligation sort starts in BTreeMap need-ID order.
            needs.sort_unstable_by(|a, b| {
                a.obligation_id
                    .cmp(&b.obligation_id)
                    .then(a.need_id.cmp(&b.need_id))
            });
            for need in needs {
                let amount = need.demand.min(units);
                units -= amount;
                amounts.insert(need.need_id.clone(), amount);
            }
        }
    }
    Decision::Allocate { amounts }
}

#[cfg(test)]
mod tests {
    use super::{Decision, Input, Need, decide};
    fn need(id: &str, controller: &str, obligation: &str, demand: i64) -> Need {
        Need {
            need_id: id.into(),
            interval_start: 10,
            public_critical: false,
            controller_id: controller.into(),
            obligation_id: obligation.into(),
            demand,
        }
    }

    #[test]
    fn interval_then_critical_then_controller_then_obligation() {
        let mut future = need("a", "a", "a", 10);
        future.interval_start = 20;
        future.public_critical = true;
        let mut urgent = need("b", "b", "b", 1);
        urgent.public_critical = true;
        let input = Input {
            available: 4,
            needs: vec![
                future,
                urgent,
                need("c", "a", "z", 1),
                need("e", "a", "a", 2),
                need("d", "a", "a", 1),
                need("f", "b", "b", 4),
            ],
        };
        // Current P0 gets one. Of the remaining three, a wins the
        // fractional tie with b, then consumes d before e before c.
        assert_eq!(
            decide(input),
            Decision::Allocate {
                amounts: [
                    ("a".into(), 0),
                    ("b".into(), 1),
                    ("c".into(), 0),
                    ("d".into(), 1),
                    ("e".into(), 1),
                    ("f".into(), 1)
                ]
                .into()
            }
        );
    }

    #[test]
    fn totals_widen_but_one_controller_must_fit_i64() {
        let run = |available, n, m| {
            decide(Input {
                available,
                needs: vec![need("a", "a", "a", n), need("z", "z", "z", m)],
            })
        };
        for (available, n, m, a, z) in [
            (0, 0, 0, 0, 0),
            (1, 1, 2, 0, 1),
            (1, 1, 1, 1, 0),
            (9, 1, 2, 1, 2),
            (i64::MAX, i64::MAX, i64::MAX, 1 << 62, (1 << 62) - 1),
        ] {
            assert_eq!(
                run(available, n, m),
                Decision::Allocate {
                    amounts: [("a".into(), a), ("z".into(), z)].into()
                }
            );
        }
        assert_eq!(run(-1, 0, 1), Decision::NumericOverflow);
        assert_eq!(
            decide(Input {
                available: 0,
                needs: vec![need("a", "a", "a", i64::MAX), need("b", "a", "b", 1)]
            }),
            Decision::NumericOverflow
        );
    }

    #[test]
    fn reject_impossible_frozen_rows() {
        for extra in [need("a", "a", "a", 0), need("b", "a", "b", -1)] {
            assert_eq!(
                decide(Input {
                    available: 1,
                    needs: vec![need("a", "a", "a", 1), extra]
                }),
                Decision::InvalidSnapshot
            );
        }
    }
}
