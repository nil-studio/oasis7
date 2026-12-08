//! Ordered ordinary recipe route and completed-path admission.
use super::{RecipeRead, RecipeRequest};
use crate::{MaterialLedgerId, MaterialStack};
use oasis7_proto::memory_budget::requested_btree_bytes;
use oasis7_world_state::state::{RecipePathError, plan_recipe_path_amounts};
use std::{cmp::Ordering, collections::BTreeSet, fmt};

pub(in crate::world) enum BindingRejection<'a> {
    DuplicateRoute(&'a str),
    Count { routes: usize, kinds: usize },
    Missing(&'a str),
    Incomplete(&'a str),
    Destination(&'a str),
    EmptyKind(&'a str),
    Kind(&'a str),
    Capacity,
}

impl fmt::Display for BindingRejection<'_> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateRoute(id) => {
                write!(out, "duplicate logistics route binding: route_id={id}")
            }
            Self::Count { routes, kinds } => write!(
                out,
                "logistics route binding count must equal distinct consumed material kinds: routes={routes} kinds={kinds}"
            ),
            Self::Missing(id) => write!(out, "logistics route not found: route_id={id}"),
            Self::Incomplete(id) => write!(out, "logistics route is not completed: route_id={id}"),
            Self::Destination(id) => {
                write!(out, "logistics route destination mismatch: route_id={id}")
            }
            Self::EmptyKind(id) => write!(
                out,
                "logistics route material kind is invalid: route_id={id}"
            ),
            Self::Kind(id) => write!(out, "logistics route material mismatch: route_id={id}"),
            Self::Capacity => out.write_str("recipe path allocation capacity overflow"),
        }
    }
}

pub(in crate::world) struct RecipeBindings<R> {
    pub(in crate::world) routes: Vec<String>,
    pub(in crate::world) paths: Vec<String>,
    _fee: R,
}

impl<R> RecipeBindings<R> {
    pub(in crate::world) fn verify<'a, 'state, S: RecipeRead<'state>>(
        &'a self,
        ledger: &'a MaterialLedgerId,
        consume: &'a [MaterialStack],
        read: &mut S,
    ) -> Result<(), RecipePathError<'a, S::Error>> {
        if !self.paths.is_empty() {
            plan_recipe_path_amounts(read, ledger, &self.routes, &self.paths, consume)?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Eq)]
struct NormalizedKind<'a>(&'a str);

impl Ord for NormalizedKind<'_> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0
            .bytes()
            .map(|byte| byte.to_ascii_lowercase())
            .cmp(other.0.bytes().map(|byte| byte.to_ascii_lowercase()))
    }
}

impl PartialOrd for NormalizedKind<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for NormalizedKind<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

fn pay_lookup<'a, S: RecipeRead<'a>>(
    count: usize,
    key: &str,
    read: &mut S,
) -> Result<(), S::Error> {
    let visits = 12 * (u64::from(count.max(1).ilog2()) + 1);
    read.charge(visits, visits.saturating_mul(key.len() as u64))
}

pub(in crate::world) fn bindings<'a, S: RecipeRead<'a>>(
    input: RecipeRequest<'a>,
    ledger: &MaterialLedgerId,
    consume: &[MaterialStack],
    read: &mut S,
) -> Result<Result<RecipeBindings<S::Reservation>, BindingRejection<'a>>, S::Error> {
    use BindingRejection::*;
    let routes = input.route_ids;
    if !routes.is_empty() {
        let Some(route_nodes) = requested_btree_bytes::<&str, ()>(routes.len()) else {
            return Ok(Err(Capacity));
        };
        let _fee = read.reserve(route_nodes)?;
        let mut seen = BTreeSet::new();
        for id in routes {
            pay_lookup(seen.len(), id, read)?;
            if !seen.insert(id.as_str()) {
                return Ok(Err(DuplicateRoute(id)));
            }
        }
        let Some(kind_nodes) = requested_btree_bytes::<NormalizedKind<'_>, ()>(consume.len())
        else {
            return Ok(Err(Capacity));
        };
        let _fee_consumed = read.reserve(kind_nodes)?;
        let mut consumed = BTreeSet::new();
        for stack in consume {
            read.charge(1, stack.kind.len() as u64)?;
            let kind = stack.kind.trim();
            if !kind.is_empty() {
                pay_lookup(consumed.len(), kind, read)?;
                consumed.insert(NormalizedKind(kind));
            }
        }
        if routes.len() != consumed.len() {
            return Ok(Err(Count {
                routes: routes.len(),
                kinds: consumed.len(),
            }));
        }
        let _fee_bound = read.reserve(route_nodes)?;
        let mut bound = BTreeSet::new();
        for id in routes {
            let Some((destination, kind)) = read.route(id)? else {
                return Ok(Err(Missing(id)));
            };
            if !read.completed_route(id)? {
                return Ok(Err(Incomplete(id)));
            }
            read.charge(
                1,
                super::ledger_bytes(destination).saturating_add(super::ledger_bytes(ledger)),
            )?;
            if destination != ledger {
                return Ok(Err(Destination(id)));
            }
            read.charge(1, kind.len() as u64)?;
            let kind = kind.trim();
            if kind.is_empty() {
                return Ok(Err(EmptyKind(id)));
            }
            pay_lookup(consumed.len(), kind, read)?;
            if !consumed.contains(&NormalizedKind(kind)) {
                return Ok(Err(Kind(id)));
            }
            pay_lookup(bound.len(), kind, read)?;
            if !bound.insert(NormalizedKind(kind)) {
                return Ok(Err(Kind(id)));
            }
        }
    }
    let path_count = if input.path_ids.is_empty() {
        routes.len()
    } else {
        input.path_ids.len()
    };
    let Some(mut bytes) = routes
        .len()
        .checked_add(path_count)
        .and_then(|count| count.checked_mul(size_of::<String>()))
    else {
        return Ok(Err(Capacity));
    };
    let mut hash_scratch = 0;
    for id in routes {
        let Some(route_bytes) = bytes.checked_add(id.len()) else {
            return Ok(Err(Capacity));
        };
        bytes = route_bytes;
        if input.path_ids.is_empty() {
            // The JSON escape bound includes one array, one string, and the
            // largest possible escape expansion of each UTF-8 byte.
            let Some(json_bytes) = id
                .len()
                .checked_mul(6)
                .and_then(|len| len.checked_add(4))
                .and_then(|len| len.max(128).checked_next_power_of_two())
            else {
                return Ok(Err(Capacity));
            };
            read.charge(1, json_bytes as u64)?;
            hash_scratch = hash_scratch.max(json_bytes);
            let Some(hash_bytes) = bytes.checked_add(64) else {
                return Ok(Err(Capacity));
            };
            bytes = hash_bytes;
        }
    }
    for id in input.path_ids {
        let Some(path_bytes) = bytes.checked_add(id.len()) else {
            return Ok(Err(Capacity));
        };
        bytes = path_bytes;
    }
    read.charge(
        routes.len().saturating_add(input.path_ids.len()) as u64,
        bytes as u64,
    )?;
    let fee = read.reserve(bytes)?;
    let mut route_ids = routes.to_vec();
    sort_ids(&mut route_ids, read)?;
    let path_ids = if input.path_ids.is_empty() {
        let _scratch = read.reserve(hash_scratch)?;
        route_ids
            .iter()
            .filter_map(|id| super::logistics_path_id(std::slice::from_ref(id)))
            .collect()
    } else {
        let mut ids = input.path_ids.to_vec();
        sort_ids(&mut ids, read)?;
        ids
    };
    Ok(Ok(RecipeBindings {
        routes: route_ids,
        paths: path_ids,
        _fee: fee,
    }))
}

fn sort_ids<'a, S: RecipeRead<'a>>(ids: &mut [String], read: &mut S) -> Result<(), S::Error> {
    if ids.len() < 2 {
        return Ok(());
    }
    let mut width = 0;
    for id in ids.iter() {
        read.charge(1, 0)?;
        width = width.max(id.len());
    }
    // Slice unstable sorting is allocation-free. Pay a conservative upper
    // bound before entering the library sorter.
    let comparisons = (ids.len() as u64)
        .saturating_mul(u64::from(ids.len().ilog2()) + 1)
        .saturating_mul(24);
    read.charge(comparisons, comparisons.saturating_mul(width as u64))?;
    ids.sort_unstable();
    Ok(())
}
