//! Private receiver for one paid market row. The caller binds the artifact
//! and call limits. The scan retains row identity, ordering and settlement.
use oasis7_wasm_abi::ModuleOutput;
use oasis7_world_state::state::module_marketplace_transition::{BidRow, BidRule};
use serde::Serialize;

pub(crate) const MODULE_ID: &str = "market.matching";
pub(crate) const VERSION: &str = "0.1.0";

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Leader {
    None,
    Best { offer: i64, order: u64 },
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Balance {
    Unread,
    Missing,
    Available(i64),
}

#[derive(Serialize)]
pub(crate) struct Probe {
    ask: i64,
    bidder_is_seller: bool,
    same_currency: bool,
    offer: i64,
    order: u64,
    leader: Leader,
    balance: Balance,
}

impl Probe {
    fn new(row: BidRow<'_>, balance: Balance) -> Self {
        let BidRow {
            listing,
            bid,
            leader,
        } = row;
        Self {
            ask: listing.price_amount,
            bidder_is_seller: bid.bidder_agent_id == listing.seller_agent_id,
            same_currency: bid.price_kind == listing.price_kind,
            offer: bid.price_amount,
            order: bid.order_id,
            leader: leader.map_or(Leader::None, |best| Leader::Best {
                offer: best.price_amount,
                order: best.order_id,
            }),
            balance,
        }
    }

    // A probe can only keep or request a read. After the read, a replacement
    // must use exactly the existing listing price. Never publish this emit.
    fn consume(&self, output: &ModuleOutput) -> Option<bool> {
        let [emit] = output.emits.as_slice() else {
            return None;
        };
        if emit.kind != "market.matching.decision.v1"
            || output.new_state.is_some()
            || output.tick_lifecycle.is_some()
            || !output.effects.is_empty()
        {
            return None;
        }
        if emit.payload == "keep" {
            return Some(false);
        }
        if matches!(self.balance, Balance::Unread) {
            return (emit.payload == "need_balance").then_some(true);
        }
        // A missing payer cannot be bound to either leg of a sale.
        if matches!(self.balance, Balance::Missing) {
            return None;
        }
        let envelope = emit.payload.as_object()?;
        let replacement = envelope.get("replace")?.as_object()?;
        (envelope.len() == 1
            && replacement.len() == 1
            && replacement.get("price")?.as_i64()? == self.ask)
            .then_some(true)
    }
}

pub(crate) struct GuestRule<F, I> {
    pub(crate) call: F,
    pub(crate) invalid: I,
}

impl<C, E, F, I> BidRule<C, E> for GuestRule<F, I>
where
    F: FnMut(&mut C, &Probe) -> Result<ModuleOutput, E>,
    I: Fn() -> E,
{
    fn needs_balance(&mut self, ctx: &mut C, row: BidRow<'_>) -> Result<bool, E> {
        let probe = Probe::new(row, Balance::Unread);
        let output = (self.call)(ctx, &probe)?;
        probe.consume(&output).ok_or_else(&self.invalid)
    }

    fn replaces(
        &mut self,
        ctx: &mut C,
        row: BidRow<'_>,
        available: Option<i64>,
    ) -> Result<bool, E> {
        let balance = available.map_or(Balance::Missing, Balance::Available);
        let probe = Probe::new(row, balance);
        let output = (self.call)(ctx, &probe)?;
        probe.consume(&output).ok_or_else(&self.invalid)
    }
}
