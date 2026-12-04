//! Immutable Effects DATA producer; no transaction or execution grant.
use super::*;

/// Immutable selected DATA. This constructor cannot manufacture a transaction,
/// authority token or current-prefix guard for bootstrap/checkpoint consumers.
pub(in super::super) struct SnapshotOrder<'a, 'io, R, C> {
    prefix: FrozenEffectsPrefix<'a, 'a, 'io, R, R, C>,
}
impl<'a, 'io, R: MerkleNodeReader + ValueNodeReader, C: FnMut() -> bool>
    SnapshotOrder<'a, 'io, R, C>
{
    pub(in super::super) fn new(
        roots: &'a RootSetV1,
        source: &'a R,
        ctx: &'a mut ControlPageContext<'io, C>,
    ) -> Result<Self> {
        ctx.check()?;
        action_reader::qualify_allocations()?;
        if roots.world_id.is_empty()
            || roots.world_id.len() > 256
            || roots.state.iter().any(|r| r.node_root.len() != 64)
        {
            return Err(bad("Effects snapshot root metadata bound"));
        }
        if source.allocation_class() != Some(MemoryClass::Ordinary)
            || !source
                .allocation_budget()
                .is_some_and(|m| m.same_pool(ctx.memory))
        {
            return Err(bad("Effects snapshot source/pool"));
        }
        // RootSet's fixed binary metadata codec is bounded to 1024 bytes. The
        // same fee covers nested hex buffers and the bounded inorder scratch.
        let fee = ctx
            .memory
            .reserve(std::mem::size_of::<Self>() + 8192, MemoryClass::Ordinary)?;
        charge(ctx, 4096, 65536)?;
        roots.validate()?;
        let digest = roots.digest()?;
        Ok(Self {
            prefix: FrozenEffectsPrefix {
                delta: Vec::new(),
                anchor: SourceAnchor::Immutable { roots, digest },
                source,
                ctx,
                _fee: fee,
            },
        })
    }
    pub(in super::super) fn order(
        &mut self,
        kind: OrderKind,
    ) -> FrozenOrder<'_, 'a, 'a, 'io, R, R, C> {
        self.prefix.order(kind)
    }
    pub(in super::super) fn finish(mut self) -> Result<()> {
        self.prefix.check_source()?;
        let SourceAnchor::Immutable { roots, digest } = &self.prefix.anchor else {
            return Err(bad("Effects snapshot source kind"));
        };
        charge(self.prefix.ctx, 4096, 65536)?;
        if roots.digest()? != *digest {
            return Err(bad("Effects snapshot root changed"));
        }
        Ok(())
    }
}
