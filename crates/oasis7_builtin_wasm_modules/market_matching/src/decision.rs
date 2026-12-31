//! #11608. One row of the module market book, in the host's original order.
//! The host pays the visit before the probe. Only NeedBalance permits a read
//! at the current (post-fee) ledger position. Resume the exact same row and
//! prefix with its answer. Missing is a successful lookup, never a read error.
//! Keep the leading *row* private until the whole scan succeeds. On any
//! interrupted visit, failed lookup, invalid reply or trap discard the prefix.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    pub ask: i64,
    pub bidder_is_seller: bool,
    pub same_currency: bool,
    pub offer: i64,
    pub order: u64,
    pub leader: Leader,
    pub balance: Balance,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Leader {
    None,
    Best { offer: i64, order: u64 },
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Balance {
    Unread,
    Missing,
    Available(i64),
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    Invalid,
    Keep,
    NeedBalance,
    Replace { price: i64 },
}

pub fn decide(input: Input) -> Decision {
    // Only admitted orders may enter a scan. A leader is necessarily funded
    // at the ask, even if the ledger balance is below its offer.
    if input.ask <= 0 || input.offer <= 0 || input.order == 0 {
        return Decision::Invalid;
    }
    if let Leader::Best { offer, order } = input.leader
        && (order == 0 || offer < input.ask)
    {
        return Decision::Invalid;
    }
    if input.bidder_is_seller || !input.same_currency || input.offer < input.ask {
        return if input.balance == Balance::Unread {
            Decision::Keep
        } else {
            Decision::Invalid
        };
    }
    // Even a losing row needs its own balance read. Reordering this check
    // changes the point of cancellation and the ledger access budget.
    match input.balance {
        Balance::Unread => return Decision::NeedBalance,
        Balance::Missing => return Decision::Keep,
        Balance::Available(funds) if funds < input.ask => return Decision::Keep,
        Balance::Available(_) => {}
    }
    if let Leader::Best { offer, order } = input.leader
        && (offer > input.offer || (offer == input.offer && order <= input.order))
    {
        return Decision::Keep;
    }
    Decision::Replace { price: input.ask }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Access {
        Visit(u64),
        Read(u64),
    }

    fn row(offer: i64) -> Input {
        Input {
            ask: 5,
            bidder_is_seller: false,
            same_currency: true,
            offer,
            order: 1,
            leader: Leader::None,
            balance: Balance::Unread,
        }
    }

    // This adapter only honors protocol transitions. All filters, priority
    // comparisons and pricing must come from the guest.
    fn scan(
        book: &[(Input, Balance)],
        mut charge: impl FnMut(Access) -> Result<(), Access>,
    ) -> Result<Option<u64>, Access> {
        let mut leader = Leader::None;
        for &(mut input, answer) in book {
            charge(Access::Visit(input.order))?;
            input.leader = leader;
            match decide(input) {
                Decision::Keep => continue,
                Decision::NeedBalance => charge(Access::Read(input.order))?,
                unexpected => panic!("invalid probe result {unexpected:?}"),
            }
            input.balance = answer;
            match decide(input) {
                Decision::Keep => {}
                Decision::Replace { price } => {
                    assert_eq!(price, input.ask);
                    leader = Leader::Best {
                        offer: input.offer,
                        order: input.order,
                    };
                }
                unexpected => panic!("invalid resume result {unexpected:?}"),
            }
        }
        Ok(match leader {
            Leader::None => None,
            Leader::Best { order, .. } => Some(order),
        })
    }

    #[test]
    fn matches_native_book_vectors_and_all_interruption_points() {
        // Same independent oracle as #11618. No world-state dependency. Each
        // case fixes its own access and eligibility before running the guest.
        use Balance::{Available, Missing, Unread};
        let cases = [
            (
                Input {
                    bidder_is_seller: true,
                    ..row(9)
                },
                Unread,
                false,
            ),
            (
                Input {
                    same_currency: false,
                    ..row(7)
                },
                Unread,
                false,
            ),
            (row(4), Unread, false),
            (row(9), Missing, false),
            (row(8), Available(4), false),
            (row(5), Available(5), true),
            (row(8), Available(5), true),
            (row(8), Available(8), true),
            (row(10), Available(8), true),
        ];
        assert_eq!(scan(&[], |_| panic!("empty book")), Ok(None));
        let mut cuts = 0;
        for mut code in 0..cases.len().pow(3) {
            let mut trace = Vec::new();
            let mut candidates = Vec::new();
            let book = [3, 1, 2].map(|order| {
                let (mut input, answer, eligible) = cases[code % cases.len()];
                code /= cases.len();
                input.order = order;
                trace.push(Access::Visit(order));
                if answer != Unread {
                    trace.push(Access::Read(order));
                }
                if eligible {
                    candidates.push((std::cmp::Reverse(input.offer), order));
                }
                (input, answer)
            });
            let winner = candidates.into_iter().min().map(|(_, order)| order);
            for budget in 0..=trace.len() {
                let mut consumed = 0;
                let result = scan(&book, |access| {
                    assert_eq!(access, trace[consumed]);
                    if consumed == budget {
                        return Err(access);
                    }
                    consumed += 1;
                    Ok(())
                });
                assert_eq!(consumed, budget);
                if budget == trace.len() {
                    assert_eq!(result, Ok(winner));
                } else {
                    assert_eq!(result, Err(trace[budget]));
                    cuts += 1;
                }
            }
        }
        assert_eq!(cuts, 3645);
    }

    #[test]
    fn exact_tie_preserves_first_row_and_price_is_always_the_ask() {
        let mut input = Input {
            balance: Balance::Available(5),
            offer: i64::MAX,
            order: u64::MAX,
            ..row(5)
        };
        assert_eq!(decide(input), Decision::Replace { price: 5 });
        input.leader = Leader::Best {
            offer: i64::MAX,
            order: u64::MAX,
        };
        assert_eq!(decide(input), Decision::Keep);
        input.order = 1;
        assert_eq!(decide(input), Decision::Replace { price: 5 });
        input.balance = Balance::Available(i64::MIN);
        assert_eq!(decide(input), Decision::Keep);
    }

    #[test]
    fn rejects_malformed_prefix_and_unsolicited_ledger_answers() {
        for input in [
            Input { ask: 0, ..row(9) },
            Input { order: 0, ..row(9) },
            row(-1),
            Input {
                leader: Leader::Best { offer: 4, order: 1 },
                ..row(9)
            },
            Input {
                leader: Leader::Best { offer: 7, order: 0 },
                ..row(9)
            },
            Input {
                balance: Balance::Missing,
                ..row(4)
            },
        ] {
            assert_eq!(decide(input), Decision::Invalid);
        }
    }
}
