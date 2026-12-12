use std::{cmp::Ordering, convert::Infallible};

use super::{
    MATERIAL_TRANSFER_MAX_DISTANCE_KM, material_transit_loss_amount,
    material_transit_loss_bps_for_kind, material_transit_ticks,
};
use crate::{
    MaterialLedgerId, MaterialTransitPriority, RejectReason, World, state::LogisticsRouteV1,
};

const MAX_HOPS: usize = 8;
const MAX_PATH_SEARCHES: usize = 4_096;

#[derive(Clone, Copy)]
pub(in crate::world) struct Route<'a> {
    /// The map key is authoritative even when a stored row has an older ID.
    pub id: &'a str,
    pub row: &'a LogisticsRouteV1,
    pub reserved_capacity: i64,
    pub available: bool,
}

impl Route<'_> {
    pub(super) fn is_available(self, amount: i64) -> bool {
        self.available
            && self.row.capacity_units > 0
            && self.reserved_capacity.saturating_add(amount) <= self.row.capacity_units
    }
}

/// One immutable read of the logistics graph at a specific candidate. The
/// iterator visits each current outer key once, in ascending key order.
pub(in crate::world) trait RouteSource {
    fn route_count(&self) -> usize;
    fn route(&self, key: &str) -> Option<Route<'_>>;
    fn charge_route_lookup<E>(
        &self,
        key: &str,
        meter: &mut impl FnMut(u64, u64) -> Result<(), E>,
    ) -> Result<(), E> {
        charge_lookup(self.route_count(), key, meter)
    }
    fn charge_route_scan<E>(
        &self,
        _meter: &mut impl FnMut(u64, u64) -> Result<(), E>,
    ) -> Result<(), E> {
        Ok(())
    }
    fn routes(&self) -> impl Iterator<Item = Route<'_>>;
    fn profile_count(&self) -> usize;
    fn loss_bps(&self, kind: &str) -> i64;
}

impl RouteSource for World {
    fn route_count(&self) -> usize {
        self.state.logistics_routes.len()
    }

    fn route(&self, key: &str) -> Option<Route<'_>> {
        self.state
            .logistics_routes
            .get_key_value(key)
            .map(base_route)
    }

    fn routes(&self) -> impl Iterator<Item = Route<'_>> {
        self.state.logistics_routes.iter().map(base_route)
    }

    fn profile_count(&self) -> usize {
        self.state.material_profiles.len()
    }

    fn loss_bps(&self, kind: &str) -> i64 {
        material_transit_loss_bps_for_kind(self, kind)
    }
}

fn base_route<'a>((id, row): (&'a String, &'a LogisticsRouteV1)) -> Route<'a> {
    Route {
        id,
        row,
        reserved_capacity: row.reserved_capacity_units,
        available: row.available,
    }
}

#[derive(Clone, Copy)]
pub(super) enum RequestedRoutes<'a> {
    List(&'a [String]),
    Single(&'a str),
}

impl<'a> RequestedRoutes<'a> {
    pub(super) fn new(list: &'a [String], legacy: Option<&'a str>) -> Self {
        match legacy {
            Some(id) if list.is_empty() => Self::Single(id),
            _ => Self::List(list),
        }
    }

    fn len(self) -> usize {
        match self {
            Self::List(routes) => routes.len(),
            Self::Single(_) => 1,
        }
    }

    fn ids(self) -> impl Iterator<Item = &'a str> {
        (0..self.len()).map(move |index| match self {
            Self::List(routes) => routes[index].as_str(),
            Self::Single(id) => id,
        })
    }
}

#[derive(Clone, Copy)]
pub(super) struct RoutePath<'a> {
    edges: [Option<Route<'a>>; MAX_HOPS],
    len: usize,
}

impl<'a> RoutePath<'a> {
    fn empty() -> Self {
        Self {
            edges: [None; MAX_HOPS],
            len: 0,
        }
    }

    fn push(&mut self, route: Route<'a>) {
        self.edges[self.len] = Some(route);
        self.len += 1;
    }

    fn pop(&mut self) {
        self.len -= 1;
        self.edges[self.len] = None;
    }

    pub(super) fn edges(self) -> impl Iterator<Item = Route<'a>> {
        self.edges.into_iter().take(self.len).flatten()
    }

    pub(super) fn first(&self) -> Option<Route<'a>> {
        self.edges[0]
    }
}

#[derive(Clone, Copy)]
pub(super) struct PathCost {
    pub(super) distance_km: i64,
    pub(super) tariff: i64,
    loss: i64,
}

pub(in crate::world) struct PathInput<'a> {
    pub from: &'a MaterialLedgerId,
    pub to: &'a MaterialLedgerId,
    pub kind: &'a str,
    pub amount: i64,
    pub distance_km: i64,
    pub priority: Option<MaterialTransitPriority>,
    pub legacy_id: Option<&'a str>,
    pub route_ids: &'a [String],
    pub auto_reroute: bool,
}

pub(in crate::world) struct BorrowedPathPlan<'a> {
    pub kind: &'a str,
    pub priority: Option<MaterialTransitPriority>,
    pub distance_km: i64,
    pub tariff: i64,
    pub reroute_count: u32,
    path: RoutePath<'a>,
}

impl<'a> BorrowedPathPlan<'a> {
    pub(in crate::world) fn route_ids(&self) -> impl Iterator<Item = &'a str> {
        self.path.edges().map(|route| route.id)
    }
}

pub(in crate::world) enum PathRejection<'a> {
    Reason(&'static str),
    MissingRoute(&'a str),
    LegacyTupleMismatch(&'a str),
    ExcessiveDistance(i64),
}

impl From<PathRejection<'_>> for RejectReason {
    fn from(rejection: PathRejection<'_>) -> Self {
        let note = match rejection {
            PathRejection::Reason(note) => note.to_string(),
            PathRejection::MissingRoute(id) => format!("logistics route not found: route_id={id}"),
            PathRejection::LegacyTupleMismatch(id) => {
                format!("logistics route tuple mismatch: route_id={id}")
            }
            PathRejection::ExcessiveDistance(distance_km) => {
                return Self::MaterialTransferDistanceExceeded {
                    distance_km,
                    max_distance_km: MATERIAL_TRANSFER_MAX_DISTANCE_KM,
                };
            }
        };
        Self::RuleDenied { notes: vec![note] }
    }
}

pub(super) fn unmetered<T>(result: Result<T, Infallible>) -> T {
    match result {
        Ok(value) => value,
        Err(never) => match never {},
    }
}

pub(in crate::world) fn charge_lookup<E>(
    len: usize,
    key: &str,
    meter: &mut impl FnMut(u64, u64) -> Result<(), E>,
) -> Result<(), E> {
    let height = u64::from(len.max(1).ilog2()) + 1;
    let visits = 12 * height;
    meter(
        visits,
        visits.saturating_mul(key.len() as u64).saturating_mul(2),
    )
}

fn kind_matches(stored: &str, trimmed: &str) -> bool {
    stored.len() == trimmed.len()
        && stored
            .bytes()
            .zip(trimmed.bytes())
            .all(|(stored, original)| stored == original.to_ascii_lowercase())
}

fn ledger_bytes(ledger: &MaterialLedgerId) -> u64 {
    match ledger {
        MaterialLedgerId::World => 0,
        MaterialLedgerId::Agent(id)
        | MaterialLedgerId::Site(id)
        | MaterialLedgerId::Factory(id) => id.len() as u64,
    }
}

fn charge_edge<E>(
    route: Route<'_>,
    current: &MaterialLedgerId,
    kind: &str,
    meter: &mut impl FnMut(u64, u64) -> Result<(), E>,
) -> Result<(), E> {
    meter(
        1,
        (route.id.len() as u64)
            .saturating_add(ledger_bytes(&route.row.from_ledger))
            .saturating_add(ledger_bytes(&route.row.to_ledger))
            .saturating_add(ledger_bytes(current))
            .saturating_add(route.row.kind.len() as u64)
            .saturating_add(kind.len() as u64),
    )
}

pub(super) fn requested_path<'a, E>(
    source: &'a impl RouteSource,
    input: &PathInput<'_>,
    requested: RequestedRoutes<'_>,
    kind: &str,
    meter: &mut impl FnMut(u64, u64) -> Result<(), E>,
) -> Result<Option<RoutePath<'a>>, E> {
    if requested.len() == 0 || requested.len() > MAX_HOPS {
        return Ok(None);
    }
    let mut current = input.from;
    let mut path = RoutePath::empty();
    for id in requested.ids() {
        source.charge_route_lookup(id, meter)?;
        let Some(edge) = source.route(id) else {
            return Ok(None);
        };
        charge_edge(edge, current, kind, meter)?;
        if edge.row.from_ledger != *current
            || !kind_matches(&edge.row.kind, kind)
            || visited(path, input.from, &edge.row.to_ledger, meter)?
        {
            return Ok(None);
        }
        current = &edge.row.to_ledger;
        path.push(edge);
    }
    meter(
        1,
        ledger_bytes(current).saturating_add(ledger_bytes(input.to)),
    )?;
    Ok((current == input.to).then_some(path))
}

fn visited<E>(
    path: RoutePath<'_>,
    origin: &MaterialLedgerId,
    next: &MaterialLedgerId,
    meter: &mut impl FnMut(u64, u64) -> Result<(), E>,
) -> Result<bool, E> {
    for ledger in std::iter::once(origin).chain(path.edges().map(|edge| &edge.row.to_ledger)) {
        meter(1, ledger_bytes(ledger).saturating_add(ledger_bytes(next)))?;
        if ledger == next {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn path_cost<E>(
    source: &impl RouteSource,
    path: RoutePath<'_>,
    amount: i64,
    meter: &mut impl FnMut(u64, u64) -> Result<(), E>,
) -> Result<Option<PathCost>, E> {
    let Some(first) = path.first() else {
        return Ok(None);
    };
    let mut distance_km = 0_i64;
    let mut tariff = 0_i64;
    for edge in path.edges() {
        meter(1, (2 * size_of::<i64>()) as u64)?;
        let Some(next_distance) = distance_km.checked_add(edge.row.distance_km) else {
            return Ok(None);
        };
        let Some(next_tariff) = edge
            .row
            .tariff_electricity_per_unit
            .checked_mul(amount)
            .and_then(|segment| tariff.checked_add(segment))
        else {
            return Ok(None);
        };
        distance_km = next_distance;
        tariff = next_tariff;
    }
    let kind = first.row.kind.as_str();
    charge_lookup(source.profile_count(), kind, meter)?;
    let loss = material_transit_loss_amount(amount, distance_km, source.loss_bps(kind));
    Ok(Some(PathCost {
        distance_km,
        tariff,
        loss,
    }))
}

fn wins<E>(
    path: RoutePath<'_>,
    cost: PathCost,
    previous: (RoutePath<'_>, PathCost),
    meter: &mut impl FnMut(u64, u64) -> Result<(), E>,
) -> Result<bool, E> {
    let order = |path: RoutePath<'_>, cost: PathCost| {
        (
            material_transit_ticks(cost.distance_km),
            cost.tariff,
            cost.loss,
            path.len,
        )
    };
    meter(1, (4 * size_of::<u64>()) as u64)?;
    match order(path, cost).cmp(&order(previous.0, previous.1)) {
        Ordering::Less => return Ok(true),
        Ordering::Greater => return Ok(false),
        Ordering::Equal => {}
    }
    for (candidate, prior) in path.edges().zip(previous.0.edges()) {
        meter(
            1,
            (candidate.id.len() as u64).saturating_add(prior.id.len() as u64),
        )?;
        match candidate.id.cmp(prior.id) {
            Ordering::Less => return Ok(true),
            Ordering::Greater => return Ok(false),
            Ordering::Equal => {}
        }
    }
    Ok(false)
}

struct Search<'a, 'input> {
    input: &'input PathInput<'a>,
    kind: &'a str,
    rejected_path: Option<RequestedRoutes<'a>>,
    searches: usize,
    best: Option<(RoutePath<'a>, PathCost)>,
}

impl<'a> Search<'a, '_> {
    fn explore<E>(
        &mut self,
        source: &'a impl RouteSource,
        current: &MaterialLedgerId,
        path: &mut RoutePath<'a>,
        meter: &mut impl FnMut(u64, u64) -> Result<(), E>,
    ) -> Result<(), E> {
        meter(
            1,
            ledger_bytes(current).saturating_add(ledger_bytes(self.input.to)),
        )?;
        if current == self.input.to {
            self.consider(source, *path, meter)?;
            return Ok(());
        }
        // A frame already admitted at this boundary must still finish its
        // siblings. Any direct arrival enters the case above, even past the cap.
        if self.searches >= MAX_PATH_SEARCHES || path.len >= MAX_HOPS {
            return Ok(());
        }
        source.charge_route_scan(meter)?;
        for edge in source.routes() {
            charge_edge(edge, current, self.kind, meter)?;
            if edge.row.from_ledger != *current
                || !kind_matches(&edge.row.kind, self.kind)
                || !edge.is_available(self.input.amount)
                || visited(*path, self.input.from, &edge.row.to_ledger, meter)?
            {
                continue;
            }
            self.searches = self.searches.saturating_add(1);
            path.push(edge);
            self.explore(source, &edge.row.to_ledger, path, meter)?;
            path.pop();
        }
        Ok(())
    }

    fn consider<E>(
        &mut self,
        source: &'a impl RouteSource,
        path: RoutePath<'a>,
        meter: &mut impl FnMut(u64, u64) -> Result<(), E>,
    ) -> Result<(), E> {
        if let Some(requested) = self.rejected_path.filter(|route| route.len() == path.len) {
            let mut same_path = true;
            for (edge, requested) in path.edges().zip(requested.ids()) {
                meter(
                    1,
                    (edge.id.len() as u64).saturating_add(requested.len() as u64),
                )?;
                if edge.id != requested {
                    same_path = false;
                    break;
                }
            }
            if same_path {
                return Ok(());
            }
        }
        if let Some(cost) = path_cost(source, path, self.input.amount, meter)?
            && match self.best {
                Some(previous) => wins(path, cost, previous, meter)?,
                None => true,
            }
        {
            self.best = Some((path, cost));
        }
        Ok(())
    }
}

const NO_PATH: PathRejection<'static> =
    PathRejection::Reason("no available logistics path to destination");

pub(in crate::world) fn resolve<'a, E>(
    source: &'a impl RouteSource,
    input: &PathInput<'a>,
    mut meter: impl FnMut(u64, u64) -> Result<(), E>,
) -> Result<Result<BorrowedPathPlan<'a>, PathRejection<'a>>, E> {
    meter(1, input.kind.len() as u64)?;
    let kind = input.kind.trim();
    if kind.is_empty() {
        return Ok(Err(PathRejection::Reason("material kind cannot be empty")));
    }
    if let Some(id) = input.legacy_id {
        source.charge_route_lookup(id, &mut meter)?;
        let Some(route) = source.route(id) else {
            return Ok(Err(PathRejection::MissingRoute(id)));
        };
        charge_edge(route, input.from, kind, &mut meter)?;
        meter(1, ledger_bytes(input.to))?;
        if input.route_ids.is_empty()
            && (route.row.from_ledger != *input.from
                || route.row.to_ledger != *input.to
                || !kind_matches(&route.row.kind, kind)
                || route.row.distance_km != input.distance_km
                || input
                    .priority
                    .is_some_and(|priority| priority != route.row.priority))
        {
            return Ok(Err(PathRejection::LegacyTupleMismatch(id)));
        }
    }
    let requested = RequestedRoutes::new(input.route_ids, input.legacy_id);
    let mut reroute_count = 0;
    let mut selection = None;
    if requested.len() != 0 {
        let Some(path) = requested_path(source, input, requested, kind, &mut meter)? else {
            return Ok(Err(PathRejection::Reason(
                "logistics route path is cyclic, disconnected, or incompatible",
            )));
        };
        if path.edges().all(|route| route.is_available(input.amount)) {
            let Some(cost) = path_cost(source, path, input.amount, &mut meter)? else {
                return Ok(Err(NO_PATH));
            };
            selection = Some((path, cost));
        } else if !input.auto_reroute {
            return Ok(Err(PathRejection::Reason(
                "requested logistics path is unavailable or at capacity",
            )));
        } else {
            reroute_count = 1;
        }
    }
    if selection.is_none() && input.auto_reroute {
        let mut search = Search {
            input,
            kind,
            rejected_path: (reroute_count > 0).then_some(requested),
            searches: 0,
            best: None,
        };
        search.explore(source, input.from, &mut RoutePath::empty(), &mut meter)?;
        let Some(best) = search.best else {
            return Ok(Err(NO_PATH));
        };
        selection = Some(best);
    }
    let plan = match selection {
        Some((path, cost)) => {
            let first = path.first().expect("a priced path contains an edge");
            BorrowedPathPlan {
                kind: first.row.kind.as_str(),
                priority: Some(first.row.priority),
                distance_km: cost.distance_km,
                tariff: cost.tariff,
                reroute_count,
                path,
            }
        }
        None => BorrowedPathPlan {
            kind: input.kind,
            priority: None,
            distance_km: input.distance_km,
            tariff: 0,
            reroute_count,
            path: RoutePath::empty(),
        },
    };
    if plan.distance_km > MATERIAL_TRANSFER_MAX_DISTANCE_KM {
        return Ok(Err(PathRejection::ExcessiveDistance(plan.distance_km)));
    }
    Ok(Ok(plan))
}

#[cfg(test)]
#[path = "logistics_route_source_tests.rs"]
mod tests;
