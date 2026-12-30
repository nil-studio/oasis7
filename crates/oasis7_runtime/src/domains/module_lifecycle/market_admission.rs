//! Buy-side admission after the host checks the payer and any submitted bid price.
//! Retained listing prices are deliberately validated at sale replay, not here.
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_world_state::state::ModuleArtifactListingState as Listing;
use std::fmt;

pub(crate) enum Request<'a> {
    Buy(&'a str, Option<&'a Listing>),
    Bid(&'a str, ResourceKind, i64),
}

pub(crate) enum Decision<'a> {
    Buy(&'a Listing),
    Bid(ResourceKind, i64),
    MissingSeller(&'a str),
    Insufficient {
        kind: ResourceKind,
        requested: i64,
        available: i64,
    },
    Denied(Rule),
}

pub(crate) enum Rule {
    MissingListing,
    OwnListing,
    MissingArtifact,
    MissingOwner,
    OwnArtifact,
    PioneerLease,
}

impl Rule {
    // Keep the label a separate formatting argument: the paged host meters
    // individual writes before allocating the diagnostic.
    pub(crate) fn with_note<T>(
        self,
        actor: &str,
        key: &str,
        emit: impl FnOnce(fmt::Arguments<'_>) -> T,
    ) -> T {
        let buy = "buy module artifact";
        let bid = "place module artifact bid";
        match self {
            Self::MissingListing => emit(format_args!("{buy} rejected: listing missing for {key}")),
            Self::OwnListing => emit(format_args!(
                "{buy} rejected: buyer {actor} already owns listing {key}"
            )),
            Self::MissingArtifact => emit(format_args!("{bid} rejected: missing artifact {key}")),
            Self::MissingOwner => emit(format_args!("{bid} rejected: owner missing for {key}")),
            Self::OwnArtifact => emit(format_args!(
                "{bid} rejected: bidder {actor} already owns {key}"
            )),
            Self::PioneerLease => emit(format_args!(
                "pioneer_lease_escrow_requires_starter_factory_built"
            )),
        }
    }
}

pub(crate) fn admit<'a, C, E>(
    request: Request<'a>,
    ctx: &mut C,
    seller_exists: impl FnOnce(&mut C, &str) -> Result<bool, E>,
    artifact_exists: impl FnOnce(&mut C) -> Result<bool, E>,
    owner: impl FnOnce(&mut C) -> Result<Option<&'a str>, E>,
    has_lease: impl FnOnce(&mut C) -> Result<bool, E>,
    balance: impl FnOnce(&mut C, ResourceKind) -> Result<i64, E>,
) -> Result<Decision<'a>, E> {
    use Decision::*;
    let (kind, requested, accepted) = match request {
        Request::Buy(_, None) => return Ok(Denied(Rule::MissingListing)),
        Request::Buy(buyer, Some(listing)) => {
            if buyer == listing.seller_agent_id {
                return Ok(Denied(Rule::OwnListing));
            }
            if !seller_exists(ctx, &listing.seller_agent_id)? {
                return Ok(MissingSeller(&listing.seller_agent_id));
            }
            (listing.price_kind, listing.price_amount, Buy(listing))
        }
        Request::Bid(bidder, kind, amount) => {
            if !artifact_exists(ctx)? {
                return Ok(Denied(Rule::MissingArtifact));
            }
            let Some(current) = owner(ctx)? else {
                return Ok(Denied(Rule::MissingOwner));
            };
            if current == bidder {
                return Ok(Denied(Rule::OwnArtifact));
            }
            (kind, amount, Bid(kind, amount))
        }
    };
    if has_lease(ctx)? {
        return Ok(Denied(Rule::PioneerLease));
    }
    let available = balance(ctx, kind)?;
    Ok(if available < requested {
        Insufficient {
            kind,
            requested,
            available,
        }
    } else {
        accepted
    })
}

#[cfg(test)]
#[path = "../../../tests/unit/module_market_admission_tests.rs"]
mod tests;
