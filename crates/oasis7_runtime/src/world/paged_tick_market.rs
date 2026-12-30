//! Native module orders. A sale sees the just-published order and any fee debit.
//! The consuming FIFO discards the entire private frame on either append failure.
use super::super::build_factory::MapGrowth;
use super::*;
use crate::world::{
    capability_authorization_command_stage::MaterialTransferEventKind,
    module_actions::{MODULE_DELIST_FEE_AMOUNT, MODULE_DESTROY_FEE_AMOUNT, MODULE_LIST_FEE_AMOUNT},
};
use oasis7_proto::memory_budget::{MemoryClass, ReservedValue};
use oasis7_world_state::state::module_marketplace_transition::{BidRule, NativeBidRule};
use oasis7_world_state::state::{
    ModuleArtifactBidState as Bid, ModuleArtifactListingState as Listing, TickMarketBook as Book,
};
use std::fmt;

fn invalid() -> PagedActionError {
    PagedActionError::Invalid("native module market")
}
#[path = "paged_tick_artifact.rs"]
mod artifact;
type Stocks = BTreeMap<String, CommandAgentResourceUpdate>;
type BookChange = (String, ReservedValue<Book>, MapGrowth);
struct Read<'a> {
    listing: Option<&'a Listing>,
    bids: Option<&'a Vec<Bid>>,
    order: u64,
    sale: u64,
}
fn sale<C: FnMut() -> bool>(
    hash: &str,
    listing: &Listing,
    buyer: &str,
    sale_id: u64,
    bid: Option<u64>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedTickDomainEvent> {
    // A retained listing may predate current admission checks. Hot treats
    // an invalid sale as a replay failure, aborting the entire Tick.
    ctx.charge_work(2, buyer.len() as u64)?;
    if listing.price_amount <= 0 || buyer == listing.seller_agent_id {
        let diagnostic = |message: fmt::Arguments<'_>,
                          ctx: &mut ControlPageContext<'_, C>|
         -> Result<OwnedTickDomainEvent> {
            let (reason, fee) = paid_diagnostic::prepare(
                message,
                size_of::<WorldError>(),
                maximum,
                "market sale replay",
                ctx,
            )?;
            Err(StageError::PaidWorld {
                error: WorldError::ResourceBalanceInvalid { reason },
                _fee: fee,
            }
            .into())
        };
        if buyer == listing.seller_agent_id {
            return diagnostic(
                format_args!("module artifact buyer and seller cannot be the same: {buyer}"),
                ctx,
            );
        }
        return diagnostic(
            format_args!(
                "module artifact sale price must be > 0, got {}",
                listing.price_amount
            ),
            ctx,
        );
    }
    Ok(ctx.construct_tick_domain_event_body(
        DomainEventParts::ModuleArtifactSaleCompleted {
            buyer_agent_id: buyer,
            seller_agent_id: &listing.seller_agent_id,
            wasm_hash: hash,
            price_kind: &listing.price_kind,
            price_amount: listing.price_amount,
            sale_id,
            listing_order_id: &(listing.order_id > 0).then_some(listing.order_id),
            bid_order_id: &bid,
        },
        maximum,
    )?)
}
fn deny<C: FnMut() -> bool>(
    id: u64,
    msg: fmt::Arguments<'_>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedTickDomainEvent> {
    let (note, _fee) = paid_diagnostic::prepare(
        msg,
        size_of::<String>(),
        maximum,
        "module market reason",
        ctx,
    )?;
    denied(id, &note, maximum, ctx)
}
impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    fn market_read<'a>(
        &'a self,
        key: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Read<'a>> {
        let base = &self.base.state;
        let market = &self.modules.market;
        ctx.charge_work(6, 32)?;
        pay_lookup(market.books.len(), key, ctx)?;
        let (listing, bids) = if let Some(book) = market.books.get(key) {
            if !book.uses_budget(ctx.memory_budget()) {
                return Err(invalid());
            }
            (book.listing.as_ref(), book.bids.as_ref())
        } else {
            pay_lookup(base.module_artifact_listings.len(), key, ctx)?;
            pay_lookup(base.module_artifact_bids.len(), key, ctx)?;
            (
                base.module_artifact_listings.get(key),
                base.module_artifact_bids.get(key),
            )
        };
        Ok(Read {
            listing,
            bids,
            order: market
                .order
                .unwrap_or(base.next_module_market_order_id)
                .max(1),
            sale: market
                .sale
                .unwrap_or(base.next_module_market_sale_id)
                .max(1),
        })
    }
    fn decide_market(
        &self,
        id: u64,
        action: &Action,
        stocks: &Stocks,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<OwnedTickDomainEvent> {
        let (actor, key, label) = match action {
            Action::ListModuleArtifactForSale {
                seller_agent_id,
                wasm_hash,
                ..
            } => (seller_agent_id, wasm_hash, "list module artifact"),
            Action::DelistModuleArtifact {
                seller_agent_id,
                wasm_hash,
            } => (seller_agent_id, wasm_hash, "delist module artifact"),
            Action::DestroyModuleArtifact {
                owner_agent_id,
                wasm_hash,
                ..
            } => (owner_agent_id, wasm_hash, "destroy module artifact"),
            Action::PlaceModuleArtifactBid {
                bidder_agent_id,
                wasm_hash,
                ..
            } => (bidder_agent_id, wasm_hash, "place module artifact bid"),
            Action::CancelModuleArtifactBid {
                bidder_agent_id,
                wasm_hash,
                ..
            } => (bidder_agent_id, wasm_hash, "cancel module artifact bid"),
            Action::BuyModuleArtifact {
                buyer_agent_id,
                wasm_hash,
            } => (buyer_agent_id, wasm_hash, "buy module artifact"),
            _ => return Err(invalid()),
        };
        ctx.charge_work(12, (actor.len() as u64).saturating_mul(4))?;
        let Some(payer_row) = payer(&self.agents, stocks, actor, ctx)? else {
            return rejection(
                id,
                RejectReasonParts::AgentNotFound { agent_id: actor },
                maximum,
                ctx,
            );
        };
        macro_rules! reject {($($msg:tt)*)=>{return deny(id,format_args!($($msg)*),maximum,ctx)}}
        macro_rules! require {
            ($kind:expr,$cost:expr) => {{
                if self
                    .organization
                    .actor_has_unbuilt_pioneer_lease(actor, &self.factories, ctx)?
                {
                    reject!("pioneer_lease_escrow_requires_starter_factory_built");
                }
                let kind = $kind;
                let requested = $cost;
                let available = payer_row.amount(&self.agents, actor, kind, ctx)?;
                if available < requested {
                    return rejection(
                        id,
                        RejectReasonParts::InsufficientResource {
                            agent_id: actor,
                            kind: &kind,
                            requested,
                            available,
                        },
                        maximum,
                        ctx,
                    );
                }
            }};
        }
        match action {
            Action::ListModuleArtifactForSale { price_amount, .. }
            | Action::PlaceModuleArtifactBid { price_amount, .. }
                if *price_amount <= 0 =>
            {
                return rejection(
                    id,
                    RejectReasonParts::InvalidAmount {
                        amount: *price_amount,
                    },
                    maximum,
                    ctx,
                );
            }
            Action::DestroyModuleArtifact { reason, .. } => {
                ctx.charge_work(1, reason.len() as u64)?;
                if reason.trim().is_empty() {
                    reject!("destroy module artifact rejected: reason is empty");
                }
            }
            _ => {}
        }
        let book = self.market_read(key, ctx)?;
        let view = self.modules.view();
        let wasm_hash = key.as_str();
        if let Action::CancelModuleArtifactBid { bid_order_id, .. } = action {
            let Some(bids) = book.bids else {
                reject!("{label} rejected: no bids for {key}");
            };
            for bid in bids {
                ctx.charge_work(2, actor.len() as u64)?;
                if bid.order_id == *bid_order_id && bid.bidder_agent_id == *actor {
                    return Ok(ctx.construct_tick_domain_event_body(
                        DomainEventParts::ModuleArtifactBidCancelled {
                            bidder_agent_id: actor,
                            wasm_hash,
                            order_id: *bid_order_id,
                            reason: "cancelled_by_bidder",
                        },
                        maximum,
                    )?);
                }
            }
            reject!("{label} rejected: bid {bid_order_id} not found for {actor}");
        }
        use crate::domains::module_lifecycle::market_admission::{Decision, Request, admit};
        let request = match action {
            Action::BuyModuleArtifact { .. } => Some(Request::Buy(actor, book.listing)),
            Action::PlaceModuleArtifactBid {
                price_kind,
                price_amount,
                ..
            } => Some(Request::Bid(actor, *price_kind, *price_amount)),
            _ => None,
        };
        if let Some(request) = request {
            let decision = admit(
                request,
                ctx,
                |ctx, seller| self.agents.build_actor_exists(seller, ctx),
                |ctx| view.has_module_artifact(key, ctx),
                |ctx| view.artifact_owner(key, ctx),
                |ctx| {
                    self.organization
                        .actor_has_unbuilt_pioneer_lease(actor, &self.factories, ctx)
                },
                |ctx, kind| payer_row.amount(&self.agents, actor, kind, ctx),
            )?;
            return match decision {
                Decision::Buy(listing) => sale(key, listing, actor, book.sale, None, maximum, ctx),
                Decision::Bid(kind, price_amount) => Ok(ctx.construct_tick_domain_event_body(
                    DomainEventParts::ModuleArtifactBidPlaced {
                        bidder_agent_id: actor,
                        wasm_hash,
                        order_id: book.order,
                        price_kind: &kind,
                        price_amount,
                    },
                    maximum,
                )?),
                Decision::MissingSeller(seller) => rejection(
                    id,
                    RejectReasonParts::AgentNotFound { agent_id: seller },
                    maximum,
                    ctx,
                ),
                Decision::Insufficient {
                    kind,
                    requested,
                    available,
                } => rejection(
                    id,
                    RejectReasonParts::InsufficientResource {
                        agent_id: actor,
                        kind: &kind,
                        requested,
                        available,
                    },
                    maximum,
                    ctx,
                ),
                Decision::Denied(rule) => {
                    rule.with_note(actor, key, |msg| deny(id, msg, maximum, ctx))
                }
            };
        }
        let mut order_id = None;
        if matches!(action, Action::DelistModuleArtifact { .. }) {
            let Some(listing) = book.listing else {
                reject!("{label} rejected: listing missing for {key}");
            };
            if listing.seller_agent_id != *actor {
                reject!("{label} rejected: seller {actor} does not own listing {key}");
            }
            order_id = (listing.order_id > 0).then_some(listing.order_id);
        } else if !view.has_module_artifact(key, ctx)? {
            reject!("{label} rejected: missing artifact {key}");
        }
        let Some(owner) = view.artifact_owner(key, ctx)? else {
            reject!("{label} rejected: owner missing for {key}");
        };
        if owner != actor {
            let role = if matches!(action, Action::DestroyModuleArtifact { .. }) {
                "owner"
            } else {
                "seller"
            };
            reject!("{label} rejected: {role} {actor} does not own {key} (owner {owner})");
        }
        let parts = match action {
            Action::ListModuleArtifactForSale {
                price_kind,
                price_amount,
                ..
            } => {
                require!(ResourceKind::Data, MODULE_LIST_FEE_AMOUNT);
                DomainEventParts::ModuleArtifactListed {
                    seller_agent_id: actor,
                    wasm_hash,
                    order_id: book.order,
                    price_kind,
                    price_amount: *price_amount,
                    fee_kind: &ResourceKind::Data,
                    fee_amount: MODULE_LIST_FEE_AMOUNT,
                }
            }
            Action::DelistModuleArtifact { .. } => {
                require!(ResourceKind::Data, MODULE_DELIST_FEE_AMOUNT);
                DomainEventParts::ModuleArtifactDelisted {
                    seller_agent_id: actor,
                    wasm_hash,
                    order_id: &order_id,
                    fee_kind: &ResourceKind::Data,
                    fee_amount: MODULE_DELIST_FEE_AMOUNT,
                }
            }
            Action::DestroyModuleArtifact { reason, .. } => {
                // The current native FIFO admits only empty active and instance sets.
                // Recheck the latest rows as the module lifecycle may extend this front.
                let mut instances = view.iter_instances(ctx)?;
                while let Some((_, instance)) = instances.next(ctx)? {
                    ctx.charge_work(2, key.len() as u64)?;
                    if instance.active && instance.wasm_hash == *key {
                        reject!("{label} rejected: artifact {key} is used by active module");
                    }
                }
                let mut active = view.iter_active(ctx)?;
                'registry: while let Some((module, version)) = active.next(ctx)? {
                    let mut instances = view.iter_instances(ctx)?;
                    while let Some((_, instance)) = instances.next(ctx)? {
                        ctx.charge_work(2, module.len() as u64)?;
                        if instance.module_id == module {
                            continue 'registry;
                        }
                    }
                    let record = super::super::module_read_view::paid_module_record_key(
                        module, version, maximum, ctx,
                    )?;
                    ctx.charge_work(2, key.len() as u64)?;
                    if view
                        .record(&record, ctx)?
                        .is_some_and(|r| r.manifest.wasm_hash == *key)
                    {
                        reject!("{label} rejected: artifact {key} is used by active module");
                    }
                }
                require!(ResourceKind::Electricity, MODULE_DESTROY_FEE_AMOUNT);
                DomainEventParts::ModuleArtifactDestroyed {
                    owner_agent_id: actor,
                    wasm_hash,
                    reason,
                    fee_kind: &ResourceKind::Electricity,
                    fee_amount: MODULE_DESTROY_FEE_AMOUNT,
                }
            }
            _ => return Err(invalid()),
        };
        Ok(ctx.construct_tick_domain_event_body(parts, maximum)?)
    }

    fn matching_market_sale<'a>(
        &self,
        key: &str,
        stocks: &Stocks,
        maximum: usize,
        ctx: &mut ControlPageContext<'a, C>,
        rule: &mut impl BidRule<ControlPageContext<'a, C>, PagedActionError>,
    ) -> Result<Option<OwnedTickDomainEvent>> {
        let book = self.market_read(key, ctx)?;
        let (Some(listing), Some(bids)) = (book.listing, book.bids) else {
            return Ok(None);
        };
        let best = listing.matching_bid_with(
            bids,
            ctx,
            |ctx, bid| {
                ctx.charge_work(7, bid.bidder_agent_id.len() as u64)?;
                Ok::<_, PagedActionError>(())
            },
            |ctx, bidder, kind| {
                let Some(buyer) = payer(&self.agents, stocks, bidder, ctx)? else {
                    return Ok(None);
                };
                Ok(Some(buyer.amount(&self.agents, bidder, kind, ctx)?))
            },
            rule,
        )?;
        best.map(|bid| {
            sale(
                key,
                listing,
                &bid.bidder_agent_id,
                book.sale,
                Some(bid.order_id),
                maximum,
                ctx,
            )
        })
        .transpose()
    }
    fn next_book(
        &self,
        body: &DomainEvent,
        key: &str,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<BookChange> {
        let mut current = self.market_read(key, ctx)?;
        if matches!(body, DomainEvent::ModuleArtifactDeployed { .. }) {
            current.listing = None;
            current.bids = None;
        }
        let mut bytes = size_of::<Book>()
            .checked_add(key.len())
            .ok_or_else(invalid)?;
        let add_bid = matches!(body, DomainEvent::ModuleArtifactBidPlaced { .. });
        let count = current
            .bids
            .map_or(0, Vec::len)
            .checked_add(usize::from(add_bid))
            .ok_or_else(invalid)?;
        bytes = bytes
            .checked_add(count.checked_mul(size_of::<Bid>()).ok_or_else(invalid)?)
            .ok_or_else(invalid)?;
        for bid in current.bids.into_iter().flatten() {
            ctx.charge_work(4, (bid.bidder_agent_id.len() as u64).saturating_mul(2))?;
            bytes = bytes
                .checked_add(bid.bidder_agent_id.len())
                .ok_or_else(invalid)?;
        }
        let new_text = match body {
            DomainEvent::ModuleArtifactBidPlaced {
                bidder_agent_id, ..
            } => bidder_agent_id.len(),
            DomainEvent::ModuleArtifactListed {
                seller_agent_id, ..
            } => seller_agent_id.len(),
            _ => 0,
        };
        bytes = bytes
            .checked_add(new_text)
            .and_then(|b| b.checked_add(current.listing.map_or(0, |l| l.seller_agent_id.len())))
            .filter(|b| *b <= maximum)
            .ok_or_else(invalid)?;
        ctx.charge_work(16, bytes as u64)?;
        let books = &self.modules.market.books;
        pay_lookup(books.len(), key, ctx)?;
        let n = books
            .len()
            .checked_add(usize::from(!books.contains_key(key)))
            .ok_or_else(invalid)?;
        pay_lookup(n, key, ctx)?;
        let growth = MapGrowth::prepare::<String, ReservedValue<Book>, _>(
            n,
            self.modules.book_nodes.as_ref(),
            ctx,
        )?;
        let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        let mut book = Book {
            listing: current.listing.cloned(),
            bids: None,
        };
        if current.bids.is_some() || add_bid {
            let mut bids = Vec::with_capacity(count);
            if let Some(before) = current.bids {
                bids.extend(before.iter().cloned());
            }
            book.bids = Some(bids);
        }
        let now = self.clock.time();
        let mut remove = None;
        match body {
            DomainEvent::ModuleArtifactListed {
                seller_agent_id,
                price_kind,
                price_amount,
                order_id,
                ..
            } => {
                book.listing = Some(Listing {
                    seller_agent_id: seller_agent_id.clone(),
                    order_id: *order_id,
                    price_kind: *price_kind,
                    price_amount: *price_amount,
                    listed_at: now,
                })
            }
            DomainEvent::ModuleArtifactDelisted { .. } => book.listing = None,
            DomainEvent::ModuleArtifactDeployed { .. }
            | DomainEvent::ModuleArtifactDestroyed { .. } => book = Book::default(),
            DomainEvent::ModuleArtifactBidPlaced {
                bidder_agent_id,
                price_kind,
                price_amount,
                order_id,
                ..
            } => book.bids.as_mut().ok_or_else(invalid)?.push(Bid {
                order_id: *order_id,
                bidder_agent_id: bidder_agent_id.clone(),
                price_kind: *price_kind,
                price_amount: *price_amount,
                bid_at: now,
            }),
            DomainEvent::ModuleArtifactBidCancelled {
                order_id,
                bidder_agent_id,
                ..
            } => remove = Some((*order_id, bidder_agent_id)),
            DomainEvent::ModuleArtifactSaleCompleted {
                buyer_agent_id,
                seller_agent_id,
                bid_order_id,
                ..
            } => {
                ctx.charge_work(2, seller_agent_id.len() as u64)?;
                if self.modules.view().artifact_owner(key, ctx)? != Some(seller_agent_id.as_str()) {
                    return Err(invalid());
                }
                book.listing = None;
                remove = bid_order_id.map(|id| (id, buyer_agent_id));
            }
            _ => return Err(invalid()),
        }
        if let Some((order, buyer)) = remove {
            let bids = book.bids.as_mut().ok_or_else(invalid)?;
            let before = bids.len();
            bids.retain(|bid| bid.order_id != order || bid.bidder_agent_id != *buyer);
            if before == bids.len() {
                return Err(invalid());
            }
            if bids.is_empty() {
                book.bids = None;
            }
        }
        Ok((key.to_owned(), fee.retain(book), growth))
    }

    fn append_market(
        &mut self,
        id: u64,
        event: OwnedTickDomainEvent,
        artifact: Option<&[u8]>,
        maximum: usize,
    ) -> Result<PublishedActionResult> {
        let body = event.value();
        let (key, actor, payment) = match body {
            DomainEvent::ModuleArtifactBidPlaced {
                bidder_agent_id,
                wasm_hash,
                ..
            }
            | DomainEvent::ModuleArtifactBidCancelled {
                bidder_agent_id,
                wasm_hash,
                ..
            } => (wasm_hash, bidder_agent_id, None),
            DomainEvent::ModuleArtifactDeployed {
                publisher_agent_id: from,
                wasm_hash,
                fee_kind,
                fee_amount,
                ..
            }
            | DomainEvent::ModuleArtifactListed {
                seller_agent_id: from,
                wasm_hash,
                fee_kind,
                fee_amount,
                ..
            }
            | DomainEvent::ModuleArtifactDelisted {
                seller_agent_id: from,
                wasm_hash,
                fee_kind,
                fee_amount,
                ..
            }
            | DomainEvent::ModuleArtifactDestroyed {
                owner_agent_id: from,
                wasm_hash,
                fee_kind,
                fee_amount,
                ..
            } => (wasm_hash, from, Some((*fee_kind, *fee_amount, None))),
            DomainEvent::ModuleArtifactSaleCompleted {
                wasm_hash,
                buyer_agent_id,
                seller_agent_id,
                price_kind,
                price_amount,
                ..
            } => (
                wasm_hash,
                buyer_agent_id,
                Some((*price_kind, *price_amount, Some(seller_agent_id.as_str()))),
            ),
            _ => return Err(invalid()),
        };
        let control = self.control;
        let stage = self.commands.stage.as_ref().ok_or_else(invalid)?;
        let fields = stage.indexed_state_root_fields(control)?;
        let commanded = fields.agent_resources;
        let now = self.clock.time();
        let (edit, stocks, fee, first, second) = control.with_io(|tx, _, _, ctx| {
            tx.contribute(|tx| {
                ctx.contribute(|ctx| {
                    ctx.charge_work(16, size_of::<PreparedGuard>() as u64)?;
                    let edit = self.next_book(body, key, maximum, ctx)?;
                    let Some((kind, amount, to)) = payment else {
                        let touch = self.agents.prepare_build_actor(actor, None, now, ctx)?;
                        return Ok::<_, PagedActionError>((edit, None, None, touch, None));
                    };
                    let from = payer(&self.agents, commanded, actor, ctx)?.ok_or_else(invalid)?;
                    let balance = from.amount(&self.agents, actor, kind, ctx)?;
                    let remainder = checked_resource_remove_v1(kind, balance, amount)
                        .map_err(|e| invalid_balance("remove", e, maximum, ctx))?;
                    let debit = from.stock(&self.agents, actor, kind, remainder, now, ctx)?;
                    let first = self.agents.prepare_actor_stock(
                        actor,
                        Some((kind, remainder)),
                        Some(now),
                        ctx,
                    )?;
                    let (credit, fee, second) = if let Some(to) = to {
                        let receiver =
                            payer(&self.agents, commanded, to, ctx)?.ok_or_else(invalid)?;
                        let before = receiver.amount(&self.agents, to, kind, ctx)?;
                        let after = checked_resource_add_v1(kind, before, amount)
                            .map_err(|e| invalid_balance("add", e, maximum, ctx))?;
                        (
                            Some(receiver.stock(&self.agents, to, kind, after, now, ctx)?),
                            None,
                            Some((to, kind, after)),
                        )
                    } else {
                        let balance = fields
                            .treasury
                            .get(&kind)
                            .or_else(|| self.base.state.resources.get(&kind))
                            .copied()
                            .unwrap_or_default();
                        (None, Some((kind, balance.saturating_add(amount))), None)
                    };
                    let input = NativeResourceTransferStock {
                        action_id: id,
                        guard: tx.guard(),
                        original: body,
                        stocks: [Some(debit), credit],
                    };
                    let stocks = stage.prepare_native_market_stocks(input, maximum, ctx)?;
                    Ok((edit, Some(stocks), fee, first, second))
                })
            })
        })?;
        let treasury = fee
            .map(|row| stage.prepare_indexed_contract_treasury(control, row))
            .transpose()?;
        if let Some(fee) = &treasury {
            fee.qualify(stage, control)?;
        }
        // Each edit is private to this consuming transaction. Prepare the second
        // actor against the first insertion's actual tree growth.
        first.apply(&mut self.agents);
        if let Some((to, kind, value)) = second {
            let row = self.contribute(|ctx| {
                self.agents
                    .prepare_actor_stock(to, Some((kind, value)), Some(now), ctx)
            })?;
            row.apply(&mut self.agents);
        }
        let modules = &mut self.modules;
        control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                match body {
                    DomainEvent::ModuleArtifactDeployed {
                        publisher_agent_id,
                        bytes_len,
                        ..
                    } => {
                        let bytes = artifact.ok_or_else(invalid)?;
                        if bytes.len() as u64 != *bytes_len {
                            return Err(invalid());
                        }
                        modules.contribute_artifact(key, Some(bytes), maximum, ctx)?;
                        modules.contribute_module_artifact_hash(key, ctx)?;
                        modules.contribute_artifact_owner(
                            key,
                            Some(publisher_agent_id),
                            maximum,
                            ctx,
                        )?;
                    }
                    DomainEvent::ModuleArtifactSaleCompleted {
                        buyer_agent_id,
                        sale_id,
                        ..
                    } => {
                        modules.contribute_artifact_owner(
                            key,
                            Some(buyer_agent_id),
                            maximum,
                            ctx,
                        )?;
                        modules.market.sale = Some(sale_id.saturating_add(1));
                    }
                    DomainEvent::ModuleArtifactDestroyed { .. } => {
                        modules.contribute_artifact_owner(key, None, maximum, ctx)?;
                        modules.contribute_artifact(key, None, maximum, ctx)?;
                        modules.retire_hash(key, ctx)?;
                    }
                    DomainEvent::ModuleArtifactListed { order_id, .. }
                    | DomainEvent::ModuleArtifactBidPlaced { order_id, .. } => {
                        modules.market.order = Some(order_id.saturating_add(1))
                    }
                    _ => {}
                }
                Ok::<_, PagedActionError>(())
            })
        })?;
        let stage = self.commands.stage.as_mut().ok_or_else(invalid)?;
        let index = stage.private_event_count();
        let cause = CausedBy::Action(id);
        let meta = TickEventMeta {
            caused_by: Some(&cause),
            ..stage.module_event_metadata()
        };
        let materials = &mut self.materials;
        let (event, normalization) = control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                let event = ctx.wrap_tick_domain_event(meta, event, maximum)?;
                let normalization = materials.prepare_normalization(maximum, ctx)?;
                Ok::<_, PagedActionError>((event, normalization))
            })
        })?;
        let agents = &mut self.agents;
        let id = stage.append_indexed_material_transfer_using(
            control,
            id,
            event,
            MaterialTransferEventKind::Market,
            stocks,
            |body| {
                control.with_io(|tx, _, _, ctx| {
                    tx.contribute(|_| agents.route_mailbox_data(body, maximum, ctx))
                })
            },
        )?;
        normalization.apply();
        if let Some(fee) = treasury {
            fee.install(stage);
        }
        let (key, value, growth) = edit;
        growth.apply(&mut modules.book_nodes);
        modules.market.books.insert(key, value);
        Ok(PublishedActionResult { id, index })
    }

    pub(in super::super) fn publish_market<'front>(
        &mut self,
        front: &FrontData,
        settled: SettledRuleAction<'front>,
        maximum: usize,
    ) -> Result<Option<(PublishedActionResult, RuleActionOrigin<'front>)>> {
        let selected = self.admitted_rule_action(front, &settled)?;
        self.ensure_tick_journal_stage()?;
        let stage = self.commands.stage.as_ref().ok_or_else(invalid)?;
        let stocks = stage
            .indexed_state_root_fields(self.control)?
            .agent_resources;
        let id = front.original.id;
        let event =
            self.contribute(|ctx| self.decide_market(id, &selected.action, stocks, maximum, ctx))?;
        let matching = match (&selected.action, event.value()) {
            (
                Action::ListModuleArtifactForSale { wasm_hash, .. },
                DomainEvent::ModuleArtifactListed { .. },
            )
            | (
                Action::PlaceModuleArtifactBid { wasm_hash, .. },
                DomainEvent::ModuleArtifactBidPlaced { .. },
            ) => Some(wasm_hash),
            _ => None,
        };
        let mut result = if matches!(event.value(), DomainEvent::ActionRejected { .. }) {
            self.publish_industry_denial(front, event, maximum)?
        } else {
            self.append_market(id, event, None, maximum)?
        };
        if let Some(hash) = matching {
            let stage = self.commands.stage.as_ref().ok_or_else(invalid)?;
            let stocks = stage
                .indexed_state_root_fields(self.control)?
                .agent_resources;
            if let Some(sale) = self.contribute(|ctx| {
                self.matching_market_sale(hash, stocks, maximum, ctx, &mut NativeBidRule)
            })? {
                result = self.append_market(id, sale, None, maximum)?;
            }
        }
        Ok(Some((result, settled.into_origin())))
    }
}

#[cfg(all(test, feature = "wasmtime"))]
#[path = "../../tests/unit/market_decision_tests.rs"]
mod tests;
