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
        let (fee, digest) = ctx.run(|ctx| {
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
            // This retained fee covers the prefix and bounded inorder scratch.
            // Root metadata hashing owns a separate transient phase in the same
            // pool; it never relies on an initialized global empty-hash cache.
            let fee = ctx
                .memory
                .reserve(std::mem::size_of::<Self>() + 8192, MemoryClass::Ordinary)?;
            let digest = ctx.root_digest(roots)?;
            Ok((fee, digest))
        })?;
        Ok(Self {
            prefix: FrozenEffectsPrefix {
                delta: Vec::new(),
                anchor: SourceAnchor::Immutable { roots, digest },
                state_on_entry: ctx.state_data.is_some(),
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
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.finish_inner()));
        match result {
            Ok(result) => {
                if result.is_err() {
                    self.prefix.ctx.poisoned = true;
                }
                result
            }
            Err(panic) => {
                self.prefix.ctx.poisoned = true;
                std::panic::resume_unwind(panic)
            }
        }
    }
    fn finish_inner(&mut self) -> Result<()> {
        self.prefix.check_source()?;
        let (roots, digest) = match &self.prefix.anchor {
            SourceAnchor::Immutable { roots, digest } => (*roots, *digest),
            _ => return Err(bad("Effects snapshot source kind")),
        };
        if self.prefix.ctx.root_digest(roots)? != digest {
            return Err(bad("Effects snapshot root changed"));
        }
        Ok(())
    }
}
