//! #11608. Test inputs for both the native selector and a future guest adapter.
//! Only the listing and rows are inputs. The oracle's read plan and chosen
//! order must stay on the harness side. No production types or wire ABI here.

pub(super) const SELLER: &str = "seller";
pub(super) const ASK: i64 = 5;

#[derive(Clone, Copy, Debug)]
pub(super) struct Row {
    pub order: u64,
    pub bidder: &'static str,
    pub same_currency: bool,
    pub offer: i64,
}

#[derive(Debug, PartialEq)]
pub(super) enum Access {
    Visit(u64),
    Balance(&'static str),
}

pub(super) struct Book {
    pub rows: [Row; 3],
    pub accesses: Vec<Access>,
    pub winner: Option<u64>,
}

pub(super) fn balance(bidder: &str) -> Option<i64> {
    match bidder {
        "missing" => None,
        "poor" => Some(4),
        "a" => Some(5),
        "b" => Some(8),
        _ => panic!("unexpected balance read for {bidder}"),
    }
}

pub(super) fn books() -> impl Iterator<Item = Book> {
    // Eligibility and required reads are fixed per input. In particular an
    // offer above available funds still qualifies if the ask is covered.
    enum Expect {
        Skip,
        Unfunded,
        Eligible,
    }
    use Expect::*;
    let cases = [
        (SELLER, true, 9, Skip),
        ("wrong", false, 7, Skip),
        ("below", true, 4, Skip),
        ("missing", true, 9, Unfunded),
        ("poor", true, 8, Unfunded),
        ("a", true, 5, Eligible),
        ("a", true, 8, Eligible),
        ("b", true, 8, Eligible),
        ("b", true, 10, Eligible),
    ];
    let radix = cases.len();
    (0..radix.pow(3)).map(move |mut index| {
        let mut accesses = Vec::new();
        let mut eligible = Vec::new();
        // Deliberately non-monotonic IDs make a first-row tie break observable.
        let rows = [3, 1, 2].map(|order| {
            let (bidder, same_currency, offer, expected) = &cases[index % radix];
            index /= radix;
            accesses.push(Access::Visit(order));
            if !matches!(expected, Skip) {
                accesses.push(Access::Balance(bidder));
            }
            if matches!(expected, Eligible) {
                eligible.push((std::cmp::Reverse(*offer), order));
            }
            Row {
                order,
                bidder,
                same_currency: *same_currency,
                offer: *offer,
            }
        });
        eligible.sort_unstable();
        Book {
            rows,
            accesses,
            winner: eligible.first().map(|&(_, order)| order),
        }
    })
}
