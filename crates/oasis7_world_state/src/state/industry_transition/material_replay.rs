//! Shared replay decisions over the latest material, logistics and actor facts.
use super::*;
use oasis7_agent_api::world_resource::checked_resource_remove_v1;
use oasis7_proto::memory_budget::requested_btree_bytes;
use std::{convert::Infallible, fmt};

/// The caller supplies latest rows and pays their lookups. Ledger balances
/// here follow replay normalization, not the action admission balance.
pub trait MaterialReplaySource<'view> {
    type Error;
    type Reservation;

    fn charge(&mut self, visits: usize, bytes: usize) -> Result<(), Self::Error>;
    fn reserve_routes(&mut self, bytes: usize) -> Result<Self::Reservation, Self::Error>;
    fn receipt(
        &mut self,
        id: ActionId,
    ) -> Result<Option<&'view MaterialTransferReceiptV1>, Self::Error>;
    fn balance(&mut self, ledger: &MaterialLedgerId, kind: &str) -> Result<i64, Self::Error>;
    fn has_transit(&mut self, id: ActionId) -> Result<bool, Self::Error>;
    fn route(&mut self, key: &str) -> Result<Option<MaterialReplayRoute>, Self::Error>;
    fn electricity(&mut self, actor: &str) -> Result<Option<i64>, Self::Error>;
}

#[derive(Clone, Copy)]
pub struct MaterialReplayRoute {
    pub available: bool,
    pub capacity: i64,
    pub reserved: i64,
}

#[derive(Clone, Copy)]
pub struct DirectTransferReplay<'a> {
    pub transfer_id: Option<ActionId>,
    pub actor: &'a str,
    pub from: &'a MaterialLedgerId,
    pub to: &'a MaterialLedgerId,
    pub kind: &'a str,
    pub amount: i64,
    pub distance_km: i64,
    pub priority: MaterialTransitPriority,
    pub route_id: Option<&'a str>,
}

impl<'a> DirectTransferReplay<'a> {
    pub fn from_event(event: &'a DomainEvent) -> Option<Self> {
        let DomainEvent::MaterialTransferred {
            transfer_id,
            requester_agent_id,
            from_ledger,
            to_ledger,
            kind,
            amount,
            distance_km,
            priority,
            route_id,
        } = event
        else {
            return None;
        };
        Some(Self {
            transfer_id: *transfer_id,
            actor: requester_agent_id,
            from: from_ledger,
            to: to_ledger,
            kind,
            amount: *amount,
            distance_km: *distance_km,
            priority: *priority,
            route_id: route_id.as_deref(),
        })
    }

    fn matches_receipt(self, receipt: &MaterialTransferReceiptV1) -> bool {
        self.transfer_id == Some(receipt.transfer_id)
            && self.actor == receipt.requester_agent_id
            && *self.from == receipt.from_ledger
            && *self.to == receipt.to_ledger
            && self.kind == receipt.kind
            && self.amount == receipt.amount
            && self.distance_km == receipt.distance_km
            && self.priority == receipt.priority
            && self.route_id == receipt.route_id.as_deref()
    }

    /// Materialize only after the destination has paid for the receipt.
    pub fn receipt(self) -> Option<MaterialTransferReceiptV1> {
        Some(MaterialTransferReceiptV1 {
            transfer_id: self.transfer_id?,
            requester_agent_id: self.actor.into(),
            from_ledger: self.from.clone(),
            to_ledger: self.to.clone(),
            kind: self.kind.into(),
            amount: self.amount,
            distance_km: self.distance_km,
            priority: self.priority,
            route_id: self.route_id.map(str::to_owned),
        })
    }
}

/// Equal identified replays still normalize World material compatibility.
/// A new transfer has two absolute balance effects, applied source first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirectTransferPlan {
    Replay,
    Apply { source: i64, destination: i64 },
}

#[derive(Clone, Copy)]
pub struct TransitStartReplay<'a> {
    pub job_id: ActionId,
    pub actor: &'a str,
    pub from: &'a MaterialLedgerId,
    pub to: &'a MaterialLedgerId,
    pub kind: &'a str,
    pub amount: i64,
    pub distance_km: i64,
    pub loss_bps: i64,
    pub priority: MaterialTransitPriority,
    pub route_id: Option<&'a str>,
    pub path_id: Option<&'a str>,
    pub route_ids: &'a [String],
    pub tariff: i64,
    pub reroute_count: u32,
    pub ready_at: WorldTime,
}

impl<'a> TransitStartReplay<'a> {
    pub fn from_event(event: &'a DomainEvent) -> Option<Self> {
        let DomainEvent::MaterialTransitStarted {
            job_id,
            requester_agent_id,
            from_ledger,
            to_ledger,
            kind,
            amount,
            distance_km,
            loss_bps,
            priority,
            route_id,
            path_id,
            route_ids,
            tariff_electricity_total,
            reroute_count,
            ready_at,
        } = event
        else {
            return None;
        };
        Some(Self {
            job_id: *job_id,
            actor: requester_agent_id,
            from: from_ledger,
            to: to_ledger,
            kind,
            amount: *amount,
            distance_km: *distance_km,
            loss_bps: *loss_bps,
            priority: *priority,
            route_id: route_id.as_deref(),
            path_id: path_id.as_deref(),
            route_ids,
            tariff: *tariff_electricity_total,
            reroute_count: *reroute_count,
            ready_at: *ready_at,
        })
    }

    /// Materialize only after the destination has paid for the pending row.
    pub fn pending(self) -> MaterialTransitJobState {
        MaterialTransitJobState {
            job_id: self.job_id,
            requester_agent_id: self.actor.into(),
            from_ledger: self.from.clone(),
            to_ledger: self.to.clone(),
            kind: self.kind.into(),
            amount: self.amount,
            distance_km: self.distance_km,
            loss_bps: self.loss_bps,
            priority: self.priority,
            route_id: self.route_id.map(str::to_owned),
            path_id: self.path_id.map(str::to_owned),
            route_ids: self.route_ids.to_vec(),
            tariff_electricity_total: self.tariff,
            reroute_count: self.reroute_count,
            ready_at: self.ready_at,
        }
    }
}

/// A pre-reserved supply shipment has no source debit. The route and actor
/// changes still apply, and its pending row keeps the original event identity.
#[derive(Debug)]
pub struct TransitStartPlan<'a, R> {
    pub source: Option<i64>,
    pub touch_actor: bool,
    pub electricity: Option<i64>,
    route_updates: BTreeMap<&'a str, i64>,
    _fee: Option<R>,
}
impl<R> TransitStartPlan<'_, R> {
    pub fn route_updates(&self) -> impl Iterator<Item = (&str, i64)> + '_ {
        self.route_updates
            .iter()
            .map(|(&key, &capacity)| (key, capacity))
    }
}

#[derive(Debug)]
pub enum MaterialReplayError<'a, E> {
    Source(E),
    Capacity,
    Rejected(MaterialReplayRejection<'a>),
}

#[derive(Debug)]
pub struct MaterialReplayRejection<'a>(Rejection<'a>);

#[derive(Debug)]
enum Rejection<'a> {
    ReceiptMismatch(ActionId),
    JobExists(ActionId),
    RouteMissing(&'a str),
    RouteCapacity(&'a str),
    MissingActor(&'a str),
    TariffInsufficient {
        actor: &'a str,
        requested: i64,
        available: i64,
    },
    TariffFailure(oasis7_agent_api::world_resource::StockError),
    Balance {
        stage: &'static str,
        reason: BalanceFault<'a>,
    },
}

#[derive(Debug)]
enum BalanceFault<'a> {
    Negative(i64),
    Insufficient {
        kind: &'a str,
        amount: i64,
        current: i64,
    },
    Overflow {
        kind: &'a str,
        amount: i64,
        current: i64,
    },
}

impl fmt::Display for MaterialReplayRejection<'_> {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Rejection::ReceiptMismatch(id) => write!(
                output,
                "direct material transfer receipt mismatch: transfer_id={id}"
            ),
            Rejection::JobExists(id) => write!(
                output,
                "material transit job already settled or pending: job_id={id}"
            ),
            Rejection::RouteMissing(key) => write!(
                output,
                "logistics route not found for transit: route_id={key}"
            ),
            Rejection::RouteCapacity(key) => write!(
                output,
                "logistics route capacity unavailable for transit: route_id={key}"
            ),
            Rejection::MissingActor(actor) => write!(output, "agent not found: {actor}"),
            Rejection::TariffInsufficient {
                actor,
                requested,
                available,
            } => write!(
                output,
                "logistics tariff escrow insufficient: requested={requested} available={available} agent={actor}"
            ),
            Rejection::TariffFailure(error) => {
                write!(output, "logistics tariff escrow failed: {error:?}")
            }
            Rejection::Balance { stage, reason } => {
                write!(output, "{stage}: ")?;
                match reason {
                    BalanceFault::Negative(amount) => {
                        write!(output, "negative material amount not allowed: {amount}")
                    }
                    BalanceFault::Insufficient {
                        kind,
                        amount,
                        current,
                    } => write!(
                        output,
                        "insufficient material {kind}: requested={amount} available={current}"
                    ),
                    BalanceFault::Overflow {
                        kind,
                        amount,
                        current,
                    } => write!(
                        output,
                        "material balance overflow: kind={kind} current={current} amount={amount}"
                    ),
                }
            }
        }
    }
}

impl MaterialReplayRejection<'_> {
    /// Preserve the original error variant. Paid callers reserve the diagnostic before converting it.
    pub fn into_world_error(self) -> WorldError {
        match self.0 {
            Rejection::MissingActor(actor) => WorldError::AgentNotFound {
                agent_id: actor.into(),
            },
            _ => invalid(self.to_string()),
        }
    }
}

fn rejection<E>(cause: Rejection<'_>) -> MaterialReplayError<'_, E> {
    MaterialReplayError::Rejected(MaterialReplayRejection(cause))
}

fn balance_fault<'a, E>(
    stage: &'static str,
    reason: BalanceFault<'a>,
) -> MaterialReplayError<'a, E> {
    rejection(Rejection::Balance { stage, reason })
}

fn added(kind: &str, current: i64, amount: i64) -> Result<i64, BalanceFault<'_>> {
    current.checked_add(amount).ok_or(BalanceFault::Overflow {
        kind,
        amount,
        current,
    })
}

fn removed(kind: &str, current: i64, amount: i64) -> Result<i64, BalanceFault<'_>> {
    if amount < 0 {
        return Err(BalanceFault::Negative(amount));
    }
    if current < amount {
        return Err(BalanceFault::Insufficient {
            kind,
            amount,
            current,
        });
    }
    Ok(current - amount)
}

fn ledger_text(id: &MaterialLedgerId) -> usize {
    match id {
        MaterialLedgerId::World => 0,
        MaterialLedgerId::Agent(owner)
        | MaterialLedgerId::Site(owner)
        | MaterialLedgerId::Factory(owner) => owner.len(),
    }
}

pub fn plan_direct_material_transfer<'event, 'view, S: MaterialReplaySource<'view>>(
    source: &mut S,
    transfer: DirectTransferReplay<'event>,
) -> Result<DirectTransferPlan, MaterialReplayError<'event, S::Error>> {
    if let Some(id) = transfer.transfer_id
        && let Some(receipt) = source.receipt(id).map_err(MaterialReplayError::Source)?
    {
        source
            .charge(
                1,
                transfer
                    .actor
                    .len()
                    .saturating_add(ledger_text(transfer.from))
                    .saturating_add(ledger_text(transfer.to))
                    .saturating_add(transfer.kind.len())
                    .saturating_add(transfer.route_id.map_or(0, str::len)),
            )
            .map_err(MaterialReplayError::Source)?;
        if transfer.matches_receipt(receipt) {
            return Ok(DirectTransferPlan::Replay);
        }
        return Err(rejection(Rejection::ReceiptMismatch(id)));
    }
    const PREFLIGHT: &str = "material transfer add preflight failed";
    if transfer.amount < 0 {
        return Err(balance_fault(
            PREFLIGHT,
            BalanceFault::Negative(transfer.amount),
        ));
    }
    let destination = source
        .balance(transfer.to, transfer.kind)
        .map_err(MaterialReplayError::Source)?;
    added(transfer.kind, destination, transfer.amount)
        .map_err(|reason| balance_fault(PREFLIGHT, reason))?;
    let from = source
        .balance(transfer.from, transfer.kind)
        .map_err(MaterialReplayError::Source)?;
    let remaining = removed(transfer.kind, from, transfer.amount)
        .map_err(|reason| balance_fault("material transfer remove failed", reason))?;
    source
        .charge(1, ledger_text(transfer.from))
        .map_err(MaterialReplayError::Source)?;
    let destination = if transfer.from == transfer.to {
        remaining
    } else {
        destination
    };
    let destination = added(transfer.kind, destination, transfer.amount)
        .map_err(|reason| balance_fault("material transfer add failed", reason))?;
    Ok(DirectTransferPlan::Apply {
        source: remaining,
        destination,
    })
}

pub fn plan_material_transit_start<'event, 'view, S: MaterialReplaySource<'view>>(
    source: &mut S,
    transit: TransitStartReplay<'event>,
    reserved: bool,
) -> Result<TransitStartPlan<'event, S::Reservation>, MaterialReplayError<'event, S::Error>> {
    if source
        .has_transit(transit.job_id)
        .map_err(MaterialReplayError::Source)?
    {
        return Err(rejection(Rejection::JobExists(transit.job_id)));
    }
    let mut route_updates = BTreeMap::new();
    let mut fee = None;
    for key in transit.route_ids {
        let route = source
            .route(key)
            .map_err(MaterialReplayError::Source)?
            .ok_or_else(|| rejection(Rejection::RouteMissing(key)))?;
        let height = (usize::BITS - route_updates.len().max(1).leading_zeros()) as usize;
        let comparisons = height.saturating_mul(12);
        source
            .charge(comparisons, comparisons.saturating_mul(key.len()))
            .map_err(MaterialReplayError::Source)?;
        let original = route_updates
            .get(key.as_str())
            .copied()
            .unwrap_or(route.reserved);
        let next = original.saturating_add(transit.amount);
        if !route.available || route.capacity <= 0 || next > route.capacity {
            return Err(rejection(Rejection::RouteCapacity(key)));
        }
        if fee.is_none() {
            let bytes = requested_btree_bytes::<&str, i64>(transit.route_ids.len())
                .ok_or(MaterialReplayError::Capacity)?;
            fee = Some(
                source
                    .reserve_routes(bytes)
                    .map_err(MaterialReplayError::Source)?,
            );
        }
        route_updates.insert(key.as_str(), next);
    }
    let electricity = source
        .electricity(transit.actor)
        .map_err(MaterialReplayError::Source)?;
    let touch_actor = electricity.is_some();
    let electricity = if transit.tariff > 0 {
        let available =
            electricity.ok_or_else(|| rejection(Rejection::MissingActor(transit.actor)))?;
        if available < transit.tariff {
            return Err(rejection(Rejection::TariffInsufficient {
                actor: transit.actor,
                requested: transit.tariff,
                available,
            }));
        }
        Some(
            checked_resource_remove_v1(ResourceKind::Electricity, available, transit.tariff)
                .map_err(|error| rejection(Rejection::TariffFailure(error)))?,
        )
    } else {
        None
    };
    let balance = if reserved {
        None
    } else {
        let current = source
            .balance(transit.from, transit.kind)
            .map_err(MaterialReplayError::Source)?;
        Some(
            removed(transit.kind, current, transit.amount)
                .map_err(|reason| balance_fault("material transit reserve failed", reason))?,
        )
    };
    Ok(TransitStartPlan {
        source: balance,
        touch_actor,
        electricity,
        route_updates,
        _fee: fee,
    })
}

pub(super) struct HotMaterialReplay<'a>(pub(super) &'a WorldState);

impl<'view> MaterialReplaySource<'view> for HotMaterialReplay<'view> {
    type Error = Infallible;
    type Reservation = ();

    fn charge(&mut self, _: usize, _: usize) -> Result<(), Self::Error> {
        Ok(())
    }
    fn reserve_routes(&mut self, _: usize) -> Result<(), Self::Error> {
        Ok(())
    }

    fn receipt(
        &mut self,
        id: ActionId,
    ) -> Result<Option<&'view MaterialTransferReceiptV1>, Self::Error> {
        Ok(self.0.direct_material_transfer_receipts.get(&id))
    }

    fn balance(&mut self, ledger: &MaterialLedgerId, kind: &str) -> Result<i64, Self::Error> {
        let row = if ledger == &MaterialLedgerId::World {
            Some(normalized_world_materials(self.0))
        } else {
            self.0.material_ledgers.get(ledger)
        };
        Ok(row
            .and_then(|row| row.get(kind))
            .copied()
            .unwrap_or_default())
    }

    fn has_transit(&mut self, id: ActionId) -> Result<bool, Self::Error> {
        Ok(self.0.pending_material_transits.contains_key(&id)
            || self.0.settled_logistics_transit_ids.contains(&id))
    }

    fn route(&mut self, key: &str) -> Result<Option<MaterialReplayRoute>, Self::Error> {
        Ok(self
            .0
            .logistics_routes
            .get(key)
            .map(|route| MaterialReplayRoute {
                available: route.available,
                capacity: route.capacity_units,
                reserved: route.reserved_capacity_units,
            }))
    }

    fn electricity(&mut self, actor: &str) -> Result<Option<i64>, Self::Error> {
        Ok(self
            .0
            .agents
            .get(actor)
            .map(|cell| cell.state.resources.get(ResourceKind::Electricity)))
    }
}

pub(super) fn hot_replay_error(error: MaterialReplayError<'_, Infallible>) -> WorldError {
    match error {
        MaterialReplayError::Rejected(error) => error.into_world_error(),
        MaterialReplayError::Capacity => invalid("material transit route reservation capacity"),
        MaterialReplayError::Source(error) => match error {},
    }
}

pub(super) fn write_material_balance(
    balances: &mut BTreeMap<String, i64>,
    kind: &str,
    amount: i64,
) {
    if amount == 0 {
        balances.remove(kind);
    } else {
        balances.insert(kind.to_owned(), amount);
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "material_replay_tests.rs"]
mod tests;
