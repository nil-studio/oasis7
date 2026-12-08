use super::{MaterialLedgerId, MaterialStack, WorldState};
use oasis7_proto::memory_budget::requested_btree_bytes;
use serde::{Deserialize, Serialize};
use std::{cmp::Ordering, collections::BTreeMap, convert::Infallible, fmt, mem::size_of};

/// Completed path authority used by recipe bindings and replay.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogisticsPathAuthorityV1 {
    pub path_id: String,
    pub route_ids: Vec<String>,
    pub from_ledger: MaterialLedgerId,
    pub to_ledger: MaterialLedgerId,
    pub kind: String,
    /// Total material quantity settled on this path. Legacy snapshots that
    /// predate quantity authority decode this as zero and fail closed.
    #[serde(default)]
    pub settled_amount: i64,
    /// Quantity charged atomically with RecipeStarted.
    #[serde(default)]
    pub remaining_recipe_amount: i64,
}

/// A completed path lookup against the caller's latest authority and funding.
/// Implementations admit scans, ordered lookups and reservations in the same
/// attempt that will consume the returned plan.
pub trait RecipePathSource<'view> {
    type Error;
    type Reservation;

    fn charge_work(&mut self, visits: u64, bytes: u64) -> Result<(), Self::Error>;
    fn reserve(&mut self, bytes: usize) -> Result<Self::Reservation, Self::Error>;
    fn path(&mut self, id: &str) -> Result<Option<&'view LogisticsPathAuthorityV1>, Self::Error>;

    /// Read the latest paid residual for this outer completed-path key.
    /// Immutable provenance remains borrowed from the original path.
    fn remaining(&mut self, _: &str, committed: i64) -> Result<i64, Self::Error> {
        Ok(committed)
    }
}

#[derive(Clone, Copy, Debug)]
struct Kind<'a>(&'a str);

impl<'a> Kind<'a> {
    fn new(kind: &'a str) -> Self {
        Self(kind.trim())
    }
}

impl Ord for Kind<'_> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0
            .bytes()
            .map(|byte| byte.to_ascii_lowercase())
            .cmp(other.0.bytes().map(|byte| byte.to_ascii_lowercase()))
    }
}
impl PartialOrd for Kind<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl PartialEq for Kind<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}
impl Eq for Kind<'_> {}

impl fmt::Display for Kind<'_> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        use fmt::Write;
        for ch in self.0.chars() {
            out.write_char(ch.to_ascii_lowercase())?;
        }
        Ok(())
    }
}

#[derive(Debug)]
pub enum RecipePathError<'a, E> {
    Source(E),
    Capacity,
    Rejected(RecipePathRejection<'a>),
}

#[derive(Debug)]
pub struct RecipePathRejection<'a>(PathRejection<'a>);

#[derive(Debug)]
enum PathRejection<'a> {
    Requirement(&'a str, i64),
    Duplicate(&'a str),
    Missing(&'a str),
    Destination(&'a str),
    Material(&'a str),
    Quantity(&'a str),
    Exhausted(&'a str),
    RouteSet,
    Overflow(Kind<'a>),
    Short(Kind<'a>, i64, i64),
}

impl fmt::Display for RecipePathRejection<'_> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            PathRejection::Requirement(kind, amount) => write!(
                out,
                "recipe path authority requirement overflow: kind={kind} amount={amount}"
            ),
            PathRejection::Duplicate(id) => {
                write!(out, "duplicate logistics path binding: path_id={id}")
            }
            PathRejection::Missing(id) => {
                write!(out, "logistics path is not completed: path_id={id}")
            }
            PathRejection::Destination(id) => {
                write!(out, "logistics path destination mismatch: path_id={id}")
            }
            PathRejection::Material(id) => {
                write!(out, "logistics path material mismatch: path_id={id}")
            }
            PathRejection::Quantity(id) => write!(
                out,
                "logistics path quantity authority is invalid: path_id={id}"
            ),
            PathRejection::Exhausted(id) => write!(
                out,
                "logistics path recipe authority is exhausted: path_id={id}"
            ),
            PathRejection::RouteSet => {
                out.write_str("logistics route binding does not match completed path authority")
            }
            PathRejection::Overflow(kind) => {
                write!(out, "logistics path quantity overflow: kind={kind}")
            }
            PathRejection::Short(kind, requested, available) => write!(
                out,
                "logistics path quantity insufficient: kind={kind} requested={requested} available={available}"
            ),
        }
    }
}

impl<'a, E> From<PathRejection<'a>> for RecipePathError<'a, E> {
    fn from(value: PathRejection<'a>) -> Self {
        Self::Rejected(RecipePathRejection(value))
    }
}

impl<E: fmt::Display> fmt::Display for RecipePathError<'_, E> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Source(error) => error.fmt(out),
            Self::Capacity => out.write_str("recipe path allocation capacity overflow"),
            Self::Rejected(reason) => reason.fmt(out),
        }
    }
}

#[derive(Debug)]
struct PathAmount<'a> {
    kind: Kind<'a>,
    id: &'a str,
    requested: i64,
    available: i64,
    allocated: i64,
}

/// The funding stays live while the caller reads the borrowed path changes.
#[derive(Debug)]
pub struct RecipePathPlan<'a, R> {
    paths: Vec<PathAmount<'a>>,
    _reservation: Option<R>,
}

impl<R> RecipePathPlan<'_, R> {
    /// Selected amounts in ascending path ID order.
    pub fn allocations(&self) -> impl Iterator<Item = (&str, i64)> + '_ {
        self.paths.iter().map(|path| (path.id, path.allocated))
    }

    /// Absolute quantities remaining after the selected amounts are consumed.
    pub fn remaining_amounts(&self) -> impl Iterator<Item = (&str, i64)> + '_ {
        self.paths
            .iter()
            .map(|path| (path.id, path.available - path.allocated))
    }
}

// Byte comparisons cannot inspect more than the supplied operand's length.
// A Rust BTree node carries at most eleven keys. Use its binary-height bound
// and a conservative per-node linear comparison bound before the lookup.
pub(super) fn charge_recipe_lookup<'view, S: RecipePathSource<'view>>(
    source: &mut S,
    count: usize,
    key_bytes: usize,
) -> Result<(), S::Error> {
    let visits = 12 * (usize::BITS - count.max(1).leading_zeros() + 1) as u64;
    source.charge_work(visits, visits.saturating_mul(key_bytes as u64))
}

fn charge_sort<'view, S: RecipePathSource<'view>>(
    source: &mut S,
    count: usize,
    max_bytes: usize,
) -> Result<(), S::Error> {
    let levels = (usize::BITS - count.max(1).leading_zeros()) as u64;
    let visits = (count as u64).saturating_mul(24 * (levels + 1));
    source.charge_work(visits, visits.saturating_mul(max_bytes as u64))
}

pub(super) fn charge_ledgers<'view, S: RecipePathSource<'view>>(
    source: &mut S,
    ledger: &MaterialLedgerId,
) -> Result<(), S::Error> {
    let bytes = match ledger {
        MaterialLedgerId::World => 0,
        MaterialLedgerId::Agent(id)
        | MaterialLedgerId::Site(id)
        | MaterialLedgerId::Factory(id) => id.len(),
    };
    source.charge_work(1, bytes as u64)
}

fn reserve_bytes(consume: usize, paths: usize, routes: usize) -> Option<usize> {
    let required = requested_btree_bytes::<Kind<'_>, (&str, i64)>(consume)?;
    let path_bytes = paths.checked_mul(size_of::<&str>() + size_of::<PathAmount<'_>>())?;
    let route_bytes = routes.checked_mul(size_of::<(&str, bool)>())?;
    required.checked_add(path_bytes)?.checked_add(route_bytes)
}

/// Validate all bound completed paths before selecting quantities, preserving
/// compatibility with the ordinary admission and historical replay callers.
pub fn plan_recipe_path_amounts<'a, 'view, S: RecipePathSource<'view>>(
    source: &mut S,
    consume_ledger: &MaterialLedgerId,
    route_ids: &'a [String],
    path_ids: &'a [String],
    consume: &'a [MaterialStack],
) -> Result<RecipePathPlan<'a, S::Reservation>, RecipePathError<'a, S::Error>> {
    use RecipePathError::{Capacity, Source};
    source.charge_work(1, 0).map_err(Source)?;
    if path_ids.is_empty() {
        return Ok(RecipePathPlan {
            paths: Vec::new(),
            _reservation: None,
        });
    }
    let bytes = reserve_bytes(consume.len(), path_ids.len(), route_ids.len()).ok_or(Capacity)?;
    let reservation = source.reserve(bytes).map_err(Source)?;
    let mut widest_kind = 0;
    let mut required_by_kind = BTreeMap::<Kind<'_>, (&'a str, i64)>::new();
    for stack in consume {
        source
            .charge_work(1, stack.kind.len() as u64)
            .map_err(Source)?;
        let kind = Kind::new(&stack.kind);
        if kind.0.is_empty() {
            continue;
        }
        widest_kind = widest_kind.max(kind.0.len());
        charge_recipe_lookup(source, required_by_kind.len() + 1, kind.0.len()).map_err(Source)?;
        let (_, required) = required_by_kind.entry(kind).or_insert((kind.0, 0));
        *required = required
            .checked_add(stack.amount)
            .ok_or(PathRejection::Requirement(&stack.kind, stack.amount))?;
    }

    let mut path_order = Vec::with_capacity(path_ids.len());
    let mut widest_path = 0;
    for id in path_ids {
        source.charge_work(1, id.len() as u64).map_err(Source)?;
        path_order.push(id.as_str());
        widest_path = widest_path.max(id.len());
    }
    charge_sort(source, path_order.len(), widest_path).map_err(Source)?;
    path_order.sort_unstable();

    let mut submitted_routes = Vec::with_capacity(route_ids.len());
    let mut widest_route = 0;
    for id in route_ids {
        source.charge_work(1, id.len() as u64).map_err(Source)?;
        submitted_routes.push((id.as_str(), false));
        widest_route = widest_route.max(id.len());
    }
    charge_sort(source, submitted_routes.len(), widest_route).map_err(Source)?;
    submitted_routes.sort_unstable_by_key(|&(id, _)| id);
    submitted_routes.dedup_by_key(|entry| entry.0);

    let mut paths = Vec::with_capacity(path_order.len());
    let mut previous = None;
    let mut extra_route = false;
    for id in path_order {
        source.charge_work(1, id.len() as u64).map_err(Source)?;
        if previous.replace(id) == Some(id) {
            return Err(PathRejection::Duplicate(id).into());
        }
        let path = source
            .path(id)
            .map_err(Source)?
            .ok_or(PathRejection::Missing(id))?;
        charge_ledgers(source, consume_ledger).map_err(Source)?;
        if path.to_ledger != *consume_ledger {
            return Err(PathRejection::Destination(id).into());
        }
        source
            .charge_work(1, path.kind.len() as u64)
            .map_err(Source)?;
        let kind = Kind::new(&path.kind);
        charge_recipe_lookup(source, required_by_kind.len(), kind.0.len()).map_err(Source)?;
        let &(kind, requested) = required_by_kind
            .get(&kind)
            .ok_or(PathRejection::Material(id))?;
        if path.settled_amount < 0 {
            return Err(PathRejection::Quantity(id).into());
        }
        let available = source
            .remaining(id, path.remaining_recipe_amount)
            .map_err(Source)?;
        if available < 0 || available > path.settled_amount {
            return Err(PathRejection::Quantity(id).into());
        }
        if available == 0 {
            return Err(PathRejection::Exhausted(id).into());
        }
        if !submitted_routes.is_empty() {
            for route in &path.route_ids {
                charge_recipe_lookup(source, submitted_routes.len(), route.len())
                    .map_err(Source)?;
                match submitted_routes.binary_search_by(|&(id, _)| id.cmp(route.as_str())) {
                    Ok(index) => submitted_routes[index].1 = true,
                    Err(_) => extra_route = true,
                }
            }
        }
        paths.push(PathAmount {
            kind: Kind(kind),
            id,
            requested,
            available,
            allocated: 0,
        });
    }
    source
        .charge_work(submitted_routes.len() as u64, 0)
        .map_err(Source)?;
    if extra_route || submitted_routes.iter().any(|&(_, seen)| !seen) {
        return Err(PathRejection::RouteSet.into());
    }

    charge_sort(source, paths.len(), widest_kind.saturating_add(widest_path)).map_err(Source)?;
    paths.sort_unstable_by_key(|path| (path.kind, path.id));
    source
        .charge_work(
            paths.len() as u64,
            (paths.len() as u64).saturating_mul(widest_kind as u64),
        )
        .map_err(Source)?;
    for group in paths.chunk_by_mut(|left, right| left.kind == right.kind) {
        let kind = group[0].kind;
        let requested = group[0].requested;
        let mut available = 0_i64;
        for path in &*group {
            source.charge_work(1, 0).map_err(Source)?;
            available = available
                .checked_add(path.available)
                .ok_or(PathRejection::Overflow(kind))?;
        }
        if available < requested {
            return Err(PathRejection::Short(kind, requested, available).into());
        }
        let mut remaining = requested;
        for path in group {
            if remaining <= 0 {
                break;
            }
            source.charge_work(1, 0).map_err(Source)?;
            path.allocated = path.available.min(remaining);
            remaining -= path.allocated;
        }
    }
    source.charge_work(paths.len() as u64, 0).map_err(Source)?;
    paths.retain(|path| path.allocated != 0);
    charge_sort(source, paths.len(), widest_path).map_err(Source)?;
    paths.sort_unstable_by_key(|path| path.id);
    Ok(RecipePathPlan {
        paths,
        _reservation: Some(reservation),
    })
}

pub(super) struct HotRecipeSource<'a>(pub(super) &'a WorldState);

impl<'a> RecipePathSource<'a> for HotRecipeSource<'a> {
    type Error = Infallible;
    type Reservation = ();

    fn charge_work(&mut self, _: u64, _: u64) -> Result<(), Self::Error> {
        Ok(())
    }
    fn reserve(&mut self, _: usize) -> Result<Self::Reservation, Self::Error> {
        Ok(())
    }
    fn path(&mut self, id: &str) -> Result<Option<&'a LogisticsPathAuthorityV1>, Self::Error> {
        Ok(self.0.completed_logistics_paths.get(id))
    }
}

impl WorldState {
    /// Deterministically allocate completed path authority in path ID order.
    pub fn allocate_recipe_path_amounts(
        &self,
        consume_ledger: &MaterialLedgerId,
        route_ids: &[String],
        path_ids: &[String],
        consume: &[MaterialStack],
    ) -> Result<BTreeMap<String, i64>, String> {
        plan_recipe_path_amounts(
            &mut HotRecipeSource(self),
            consume_ledger,
            route_ids,
            path_ids,
            consume,
        )
        .map(|plan| {
            plan.allocations()
                .map(|(id, amount)| (id.to_owned(), amount))
                .collect()
        })
        .map_err(|error| error.to_string())
    }
}
