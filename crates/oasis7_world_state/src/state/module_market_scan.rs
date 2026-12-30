//! Ordered market scan shared by prepared and paged books. Only the
//! current row may replace the leader. No winner escapes a failed read.
use super::{ModuleArtifactBidState as Bid, ModuleArtifactListingState as Listing, ResourceKind};

#[derive(Clone, Copy)]
pub struct BidRow<'a> {
    pub listing: &'a Listing,
    pub bid: &'a Bid,
    pub leader: Option<&'a Bid>,
}

pub trait BidRule<C, E> {
    fn needs_balance(&mut self, ctx: &mut C, row: BidRow<'_>) -> Result<bool, E>;

    fn replaces(&mut self, ctx: &mut C, row: BidRow<'_>, available: Option<i64>)
    -> Result<bool, E>;
}

pub struct NativeBidRule;

impl<C, E> BidRule<C, E> for NativeBidRule {
    fn needs_balance(&mut self, _: &mut C, row: BidRow<'_>) -> Result<bool, E> {
        let BidRow { listing, bid, .. } = row;
        Ok(bid.bidder_agent_id != listing.seller_agent_id
            && bid.price_kind == listing.price_kind
            && bid.price_amount >= listing.price_amount)
    }

    fn replaces(&mut self, _: &mut C, row: BidRow<'_>, available: Option<i64>) -> Result<bool, E> {
        let Some(available) = available else {
            return Ok(false);
        };
        if available < row.listing.price_amount {
            return Ok(false);
        }
        let bid = row.bid;
        Ok(row.leader.is_none_or(|current| {
            bid.price_amount > current.price_amount
                || (bid.price_amount == current.price_amount && bid.order_id < current.order_id)
        }))
    }
}

impl Listing {
    /// Select in book order, charging every row before filtering. The host
    /// supplies balances at its own read point, including any earlier fee.
    pub fn matching_bid<'a, C, E>(
        &self,
        bids: &'a [Bid],
        ctx: &mut C,
        visit: impl FnMut(&mut C, &Bid) -> Result<(), E>,
        balance: impl FnMut(&mut C, &str, ResourceKind) -> Result<Option<i64>, E>,
    ) -> Result<Option<&'a Bid>, E> {
        self.matching_bid_with(bids, ctx, visit, balance, &mut NativeBidRule)
    }

    pub fn matching_bid_with<'a, C, E>(
        &self,
        bids: &'a [Bid],
        ctx: &mut C,
        mut visit: impl FnMut(&mut C, &Bid) -> Result<(), E>,
        mut balance: impl FnMut(&mut C, &str, ResourceKind) -> Result<Option<i64>, E>,
        rule: &mut impl BidRule<C, E>,
    ) -> Result<Option<&'a Bid>, E> {
        let mut leader = None;
        for bid in bids {
            visit(ctx, bid)?;
            let row = BidRow {
                listing: self,
                bid,
                leader,
            };
            if rule.needs_balance(ctx, row)? {
                let available = balance(ctx, &bid.bidder_agent_id, self.price_kind)?;
                if rule.replaces(ctx, row, available)? {
                    leader = Some(bid);
                }
            }
        }
        Ok(leader)
    }
}
