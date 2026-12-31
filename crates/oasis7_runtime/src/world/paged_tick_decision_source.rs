//! A batch borrows one frame through settlement. No caller-supplied base,
//! overlay or indexed control can be substituted independently.
use super::{IndexedCommandControl, MerkleNodeReader, TickFrame, module_read_view::ModuleReadView};

pub(in crate::world) struct Source<'a, 'io, 'tx, 'ctx, R: MerkleNodeReader, W, C> {
    control: &'a IndexedCommandControl<'io, 'tx, 'ctx, R, W, C>,
    base: &'a crate::World,
    view: ModuleReadView<'a>,
}

impl<'io, 'tx, 'ctx, R: MerkleNodeReader, W, C> TickFrame<'_, 'io, 'tx, 'ctx, R, W, C> {
    pub(super) fn decision_source(&self) -> Source<'_, 'io, 'tx, 'ctx, R, W, C> {
        Source {
            control: self.control,
            base: self.base,
            view: self.modules.view(),
        }
    }
}

impl<'a, 'io, 'tx, 'ctx, R: MerkleNodeReader, W, C> Source<'a, 'io, 'tx, 'ctx, R, W, C> {
    pub(in crate::world) fn control(&self) -> &'a IndexedCommandControl<'io, 'tx, 'ctx, R, W, C> {
        self.control
    }

    pub(in crate::world) fn modules(&self) -> (&'a crate::World, ModuleReadView<'a>) {
        (self.base, self.view)
    }
}
