//! Private event reduction for cancellations and matched sales only.
//! The caller supplies a paid, staged book for this event's artifact and
//! pre-reserved index space. Keep the original untouched until all checks,
//! transfers and the surrounding transaction succeed. Never rematch here.
use crate::DomainEvent;
use crate::domains::SystemDecision;
use oasis7_wasm_abi::ModuleOutput;
use oasis7_world_state::state::{ModuleArtifactBidState as Bid, TickMarketBook as Book};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const PAGE: usize = 32;

pub(crate) trait Port {
    type Error;
    fn call<D: SystemDecision>(&mut self, row: &D) -> Result<ModuleOutput, Self::Error>;
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Failure<E> {
    Call(E),
    Invalid,
    Capacity,
    MissingBook,
    NoMatch,
}

fn run<P: Port, D: SystemDecision>(port: &mut P, row: D) -> Result<D::Output, Failure<P::Error>> {
    let out = port.call(&row).map_err(Failure::Call)?;
    row.accept(&out).ok_or(Failure::Invalid)
}

fn payload<'a>(out: &'a ModuleOutput, kind: &str) -> Option<&'a Value> {
    let [emit] = out.emits.as_slice() else {
        return None;
    };
    (emit.kind == kind
        && out.effects.is_empty()
        && out.new_state.is_none()
        && out.tick_lifecycle.is_none())
    .then_some(&emit.payload)
}

#[derive(Clone, Copy, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Probe<'a> {
    Cancel {
        actor: &'a str,
        requested: u64,
        bidder: &'a str,
        order: u64,
    },
}

#[derive(Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Reply {
    Cancel {},
    NextBid {},
}

struct Row<'a>(u64, Probe<'a>);

impl<'a> SystemDecision for Row<'a> {
    const MODULE: &'static str = "market.order_admission";
    const VERSION: &'static str = "0.1.0";
    const ORIGIN: &'static str = "market-order";
    type Input = Probe<'a>;
    type Output = Reply;

    fn time(&self) -> u64 {
        self.0
    }

    fn input(&self) -> Self::Input {
        self.1
    }

    fn accept(self, out: &ModuleOutput) -> Option<Reply> {
        let value = payload(out, "market.order_admission.decision.v1")?;
        if value.as_object()?.len() != 1 {
            return None;
        }
        let reply = match value.get("kind")?.as_str()? {
            "cancel" => Reply::Cancel {},
            "next_bid" => Reply::NextBid {},
            _ => return None,
        };
        let Probe::Cancel {
            actor,
            requested,
            bidder,
            order,
        } = self.1;
        // Bind both directions: a matched sale must not leave a duplicate
        // live, nor can this edit remove another party's bid or order.
        if matches!(reply, Reply::Cancel {}) != (actor == bidder && requested == order) {
            return None;
        }
        Some(reply)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Party {
    Bidder,
    Buyer,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Target {
    party: Party,
    order: u64,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    target: Target,
    length: u64,
    next: u64,
    removed: u64,
}

#[derive(Clone, Copy, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Input<'a> {
    BidCancelled {
        order: u64,
    },
    Sale {
        bid_order: u64,
    },
    Book {
        target: Target,
        length: Option<u64>,
    },
    Page {
        cursor: Cursor,
        start: u64,
        replies: &'a [Reply],
    },
}

#[derive(Default)]
struct Edits {
    positions: [usize; PAGE],
    count: usize,
}

impl Edits {
    fn append(self, remove: &mut Vec<usize>) {
        remove.extend_from_slice(&self.positions[..self.count]);
    }
}

enum Step {
    Inspect(Target),
    More(Cursor, Edits),
    Complete {
        edits: Edits,
        clear_listing: bool,
        clear_bids: bool,
    },
    MissingBook,
    NoMatch,
}

struct Edit<'a>(u64, Input<'a>);

impl<'a> SystemDecision for Edit<'a> {
    const MODULE: &'static str = "market.book_transition";
    const VERSION: &'static str = "0.1.0";
    const ORIGIN: &'static str = "market-book";
    type Input = Input<'a>;
    type Output = Step;

    fn time(&self) -> u64 {
        self.0
    }

    fn input(&self) -> Self::Input {
        self.1
    }

    fn accept(self, out: &ModuleOutput) -> Option<Step> {
        let value = payload(out, "market.book_transition.decision.v1")?;
        let fields = value.as_object()?.len();
        let kind = value.get("kind")?.as_str()?;
        let bound = |expected| {
            let target = value.get("target")?.as_object()?;
            target.get("party")?.as_str()?;
            let actual = Target::deserialize(value.get("target")?).ok()?;
            (fields == 2 && actual == expected).then_some(actual)
        };
        let more = |expected, edits| {
            let cursor = value.get("cursor")?.as_object()?;
            let target = cursor.get("target")?.as_object()?;
            target.get("party")?.as_str()?;
            let actual = Cursor::deserialize(value.get("cursor")?).ok()?;
            let valid = kind == "continue" && fields == 3 && actual == expected;
            valid.then_some(Step::More(actual, edits))
        };
        match self.1 {
            Input::BidCancelled { order } | Input::Sale { bid_order: order } => {
                let party = match self.1 {
                    Input::BidCancelled { .. } => Party::Bidder,
                    _ => Party::Buyer,
                };
                let actual = bound(Target { party, order })?;
                (kind == "inspect").then_some(Step::Inspect(actual))
            }
            Input::Book { target, length } => match length {
                None if kind == "missing_book" => bound(target).map(|_| Step::MissingBook),
                Some(0) if kind == "no_match" => bound(target).map(|_| Step::NoMatch),
                Some(length) if length > 0 && value.get("remove")?.as_array()?.is_empty() => {
                    let cursor = Cursor {
                        target,
                        length,
                        next: 0,
                        removed: 0,
                    };
                    more(cursor, Edits::default())
                }
                _ => None,
            },
            Input::Page {
                mut cursor,
                start,
                replies,
            } => {
                let mut hits = replies.iter().enumerate().filter_map(|(i, reply)| {
                    matches!(reply, Reply::Cancel {}).then_some(start + i as u64)
                });
                cursor.next += replies.len() as u64;
                cursor.removed += hits.clone().count() as u64;
                if cursor.next == cursor.length && cursor.removed == 0 && kind == "no_match" {
                    return bound(cursor.target).map(|_| Step::NoMatch);
                }
                let mut edits = Edits::default();
                for position in value.get("remove")?.as_array()? {
                    let index = position.as_u64()?;
                    if index != hits.next()? {
                        return None;
                    }
                    edits.positions[edits.count] = usize::try_from(index).ok()?;
                    edits.count += 1;
                }
                if hits.next().is_some() {
                    return None;
                }
                if cursor.next < cursor.length {
                    return more(cursor, edits);
                }
                let clear_listing = match (value.get("listing")?.as_str()?, cursor.target.party) {
                    ("clear", Party::Buyer) => true,
                    ("keep", Party::Bidder) => false,
                    _ => return None,
                };
                let clear_bids = match value.get("bids")?.as_str()? {
                    "clear" if cursor.removed == cursor.length => true,
                    "retain_survivors" if cursor.removed < cursor.length => false,
                    _ => return None,
                };
                if kind != "complete" || fields != 4 || cursor.removed == 0 {
                    return None;
                }
                Some(Step::Complete {
                    edits,
                    clear_listing,
                    clear_bids,
                })
            }
        }
    }
}

pub(crate) enum Event<'a> {
    Cancel { bidder: &'a str, order: u64 },
    MatchedSale { buyer: &'a str, bid_order: u64 },
}

#[derive(Debug)]
pub(crate) struct Staged {
    pub(crate) clear_listing: bool,
    pub(crate) bids: Option<Vec<Bid>>,
}

pub(crate) fn stage<P: Port>(
    port: &mut P,
    now: u64,
    event: Event<'_>,
    book: Option<Vec<Bid>>,
    mut remove: Vec<usize>,
) -> Result<Staged, Failure<P::Error>> {
    let (actor, input) = match event {
        Event::Cancel { bidder, order } => (bidder, Input::BidCancelled { order }),
        Event::MatchedSale { buyer, bid_order } => (buyer, Input::Sale { bid_order }),
    };
    let length = book.as_ref().map(|rows| rows.len() as u64);
    if !remove.is_empty() || remove.capacity() < book.as_ref().map_or(0, Vec::len) {
        return Err(Failure::Capacity);
    }
    let Step::Inspect(target) = run(port, Edit(now, input))? else {
        return Err(Failure::Invalid);
    };
    let mut cursor = match run(port, Edit(now, Input::Book { target, length }))? {
        Step::More(cursor, _) => cursor,
        Step::MissingBook => return Err(Failure::MissingBook),
        Step::NoMatch => return Err(Failure::NoMatch),
        _ => return Err(Failure::Invalid),
    };
    let mut rows = book.ok_or(Failure::Invalid)?;
    for chunk in rows.chunks(PAGE) {
        let mut replies = [Reply::NextBid {}; PAGE];
        let start = cursor.next;
        for (i, bid) in chunk.iter().enumerate() {
            let probe = Probe::Cancel {
                actor,
                requested: target.order,
                bidder: &bid.bidder_agent_id,
                order: bid.order_id,
            };
            replies[i] = run(port, Row(now, probe))?;
        }
        let page = Input::Page {
            cursor,
            start,
            replies: &replies[..chunk.len()],
        };
        match run(port, Edit(now, page))? {
            Step::More(next, edits) => {
                edits.append(&mut remove);
                cursor = next;
            }
            Step::NoMatch => return Err(Failure::NoMatch),
            Step::Complete {
                edits,
                clear_listing,
                clear_bids,
            } => {
                edits.append(&mut remove);
                let mut edits = remove.into_iter().peekable();
                let mut i = 0;
                rows.retain(|_| {
                    let keep = edits.next_if_eq(&i).is_none();
                    i += 1;
                    keep
                });
                return Ok(Staged {
                    clear_listing,
                    bids: (!clear_bids).then_some(rows),
                });
            }
            _ => return Err(Failure::Invalid),
        }
    }
    Err(Failure::Invalid)
}

/// The caller has authenticated this event and owns the paid snapshot
/// and index scratch. It must check the seller, ownership, funds and both
/// payment legs in the path's original order. Never install this book alone.
/// In particular a direct purchase with no bid is not a matched sale.
pub(crate) fn stage_event<P: Port>(
    port: &mut P,
    now: u64,
    body: &DomainEvent,
    key: &str,
    mut book: Book,
    scratch: Vec<usize>,
) -> Result<Book, Failure<P::Error>> {
    let event = match body {
        DomainEvent::ModuleArtifactBidCancelled {
            wasm_hash,
            bidder_agent_id,
            order_id,
            ..
        } if wasm_hash == key => Event::Cancel {
            bidder: bidder_agent_id,
            order: *order_id,
        },
        DomainEvent::ModuleArtifactSaleCompleted {
            wasm_hash,
            buyer_agent_id,
            bid_order_id: Some(order),
            ..
        } if wasm_hash == key => Event::MatchedSale {
            buyer: buyer_agent_id,
            bid_order: *order,
        },
        _ => return Err(Failure::Invalid),
    };
    let staged = stage(port, now, event, book.bids, scratch)?;
    book.bids = staged.bids;
    if staged.clear_listing {
        book.listing = None;
    }
    Ok(book)
}

#[cfg(test)]
pub(crate) use tests::test_port;

#[cfg(test)]
#[path = "../../../tests/unit/market_book_decision_tests.rs"]
mod tests;
