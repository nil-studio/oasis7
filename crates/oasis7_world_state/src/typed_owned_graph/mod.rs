//! Borrowed graph measurement for pre-admission accounting.
// dark: #8599. Runtime consumers are connected in later slices.
use super::{ControlPageContext, ControlPageError, Result};
use std::{
    collections::{BTreeMap, BTreeSet},
    mem::size_of,
};

mod cloning;
pub use cloning::{OwnedTickAction, OwnedTickDomainEvent, OwnedTickEnvelope};
mod primitives;

fn overflow() -> ControlPageError {
    ControlPageError::Invalid("typed owned graph size")
}
fn add(a: usize, b: usize) -> Result<usize> {
    a.checked_add(b).ok_or_else(overflow)
}
fn mul(a: usize, b: usize) -> Result<usize> {
    a.checked_mul(b).ok_or_else(overflow)
}
struct Work<'a, 'io, C> {
    ctx: &'a mut ControlPageContext<'io, C>,
    fresh_empty_trees: bool,
}
impl<C: FnMut() -> bool> Work<'_, '_, C> {
    fn visit(&mut self, depth: usize) -> Result<()> {
        self.ctx.charge_work_at_depth(1, 0, depth)
    }
    fn scan(&mut self, visits: usize, bytes: usize, depth: usize) -> Result<()> {
        self.ctx
            .charge_work_at_depth(visits as u64, bytes as u64, depth)
    }
}
trait Graph: Clone {
    fn children<const RETAINED: bool, C: FnMut() -> bool>(
        &self,
        work: &mut Work<'_, '_, C>,
        depth: usize,
    ) -> Result<usize>;
}
fn children<const RETAINED: bool, T: Graph, C: FnMut() -> bool>(
    value: &T,
    work: &mut Work<'_, '_, C>,
    depth: usize,
) -> Result<usize> {
    value.children::<RETAINED, C>(work, depth)
}
macro_rules! measure_fields {
    ($walk:ident, $depth:ident, $($field:ident: $ty:ty,)*) => {{
        let bytes = 0;
        $(
            let bytes = add(bytes, children::<RETAINED, $ty, C>($field, $walk, add($depth, 1)?)?)?;
        )*
        Ok(bytes)
    }};
}

macro_rules! owned_struct {
    ($($ty:ident)::+, {$($field:ident: $ft:ty,)*}) => {
        impl Graph for $($ty)::+ {
            fn children<const RETAINED: bool, C: FnMut() -> bool>(
                &self, walk: &mut Work<'_, '_, C>, depth: usize,
            ) -> Result<usize> {
                walk.visit(depth)?;
                let Self { $($field,)* } = self;
                measure_fields!(walk, depth, $($field: $ft,)*)
            }
        }
    };
    ($($ty:ident)::+, ($($field:ident: $ft:ty,)*)) => {
        impl Graph for $($ty)::+ {
            fn children<const RETAINED: bool, C: FnMut() -> bool>(
                &self, walk: &mut Work<'_, '_, C>, depth: usize,
            ) -> Result<usize> {
                walk.visit(depth)?;
                let Self($($field,)*) = self;
                measure_fields!(walk, depth, $($field: $ft,)*)
            }
        }
    };
    ($($ty:ident)::+,) => {
        impl Graph for $($ty)::+ {
            fn children<const RETAINED: bool, C: FnMut() -> bool>(
                &self, walk: &mut Work<'_, '_, C>, depth: usize,
            ) -> Result<usize> {
                let Self = self;
                walk.visit(depth)?;
                Ok(0)
            }
        }
    };
}

macro_rules! owned_generic_struct {
    ($($ty:ident)::+, $t:ident, {$($field:ident: $ft:ty,)*}) => {
        impl<$t: Graph> Graph for $($ty)::+<$t> {
            fn children<const RETAINED: bool, C: FnMut() -> bool>(
                &self, walk: &mut Work<'_, '_, C>, depth: usize,
            ) -> Result<usize> {
                walk.visit(depth)?;
                let Self { $($field,)* } = self;
                measure_fields!(walk, depth, $($field: $ft,)*)
            }
        }
    };
}

macro_rules! owned_enum {
    ($($ty:ident)::+, {$(
        $variant:ident $({$($field:ident: $ft:ty,)*})? $(($($tuple:ident: $tt:ty,)*))?,
    )*}) => {
        impl Graph for $($ty)::+ {
            fn children<const RETAINED: bool, C: FnMut() -> bool>(
                &self, walk: &mut Work<'_, '_, C>, depth: usize,
            ) -> Result<usize> {
                walk.visit(depth)?;
                match self {
                    $(
                        Self::$variant $({$($field,)*})? $(($($tuple,)*))? => {
                            measure_fields!(walk, depth, $($($field: $ft,)*)? $($($tuple: $tt,)*)?)
                        }
                    )*
                }
            }
        }
    };
}

// dark: #8599. The generator's full index replaces these declarations when Parts land.
#[path = "generated/types_000.rs"]
mod types_000;
#[path = "generated/types_001.rs"]
mod types_001;
#[path = "generated/types_002.rs"]
mod types_002;
#[path = "generated/types_003.rs"]
mod types_003;
#[path = "generated/types_004.rs"]
mod types_004;
#[path = "generated/types_005.rs"]
mod types_005;

impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    /// Measure dynamic allocations for cloning an already-owned JSON value.
    /// This debits work without reserving memory or constructing a clone.
    pub fn tick_json_clone_allocation(
        &mut self,
        source: &serde_json::Value,
        depth: usize,
    ) -> Result<usize> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            children::<false, _, _>(
                source,
                &mut Work {
                    ctx,
                    fresh_empty_trees: false,
                },
                depth,
            )
        })
    }
}

#[cfg(test)]
mod tests;
