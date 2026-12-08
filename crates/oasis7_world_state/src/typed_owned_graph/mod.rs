//! Borrowed graph measurement for pre-admission accounting.
// dark: #8599. The generated graph and Runtime consumers are connected in later slices.
use super::{ControlPageContext, ControlPageError, Result};
use std::{
    collections::{BTreeMap, BTreeSet},
    mem::size_of,
};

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

#[cfg(test)]
mod generated_shape_tests;
