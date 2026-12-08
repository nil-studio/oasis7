//! Complete paid world-manifest DATA; no governance or activation authority.
use super::*;

/// Complete original value; graph is destroyed before its actual fee.
pub struct OwnedTickWorldManifest {
    value: Option<crate::manifest::Manifest>,
    fee: MemoryReservation,
}
impl OwnedTickWorldManifest {
    pub fn value(&self) -> &crate::manifest::Manifest {
        self.value.as_ref().expect("owned world manifest")
    }
    pub fn uses_budget(&self, budget: &oasis7_proto::memory_budget::MemoryBudget) -> bool {
        self.fee.uses_budget(budget)
    }
    /// Only an unread empty prepared slot; all checks precede the move.
    pub fn prepare_into_slot(
        mut self,
        slot: &mut Option<crate::manifest::Manifest>,
        fee: &mut MemoryReservation,
    ) -> Result<()> {
        if slot.is_some() {
            return Err(ControlPageError::Invalid(
                "world manifest destination not empty",
            ));
        }
        fee.merge(&mut self.fee)
            .map_err(ControlPageError::Invalid)?;
        *slot = self.value.take();
        Ok(())
    }
}
impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    /// Decode a concrete manifest through its existing generated canonical
    /// reader, then retain it under the same graph ownership as construction.
    /// Both complete graphs coexist under their real fees during the copy.
    pub fn decode_tick_world_manifest(
        &mut self,
        bytes: &[u8],
        maximum: usize,
    ) -> Result<OwnedTickWorldManifest> {
        self.run(|ctx| {
            let decoded = action_reader::decode_world_manifest_owned(bytes, ctx, maximum)?;
            ctx.clone_tick_world_manifest_graph(decoded.value(), maximum)
        })
    }

    pub fn clone_tick_world_manifest_graph(
        &mut self,
        source: &crate::manifest::Manifest,
        maximum: usize,
    ) -> Result<OwnedTickWorldManifest> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let dynamic = children::<false, _, _>(
                source,
                &mut Work {
                    ctx,
                    fresh_empty_trees: false,
                },
                0,
            )?;
            let fee = reserve(
                ctx,
                add(size_of::<crate::manifest::Manifest>(), dynamic)?,
                maximum,
            )?;
            Ok(OwnedTickWorldManifest {
                value: Some(source.clone()),
                fee,
            })
        })
    }
    pub fn construct_tick_world_manifest(
        &mut self,
        parts: ManifestParts<'_>,
        maximum: usize,
    ) -> Result<OwnedTickWorldManifest> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let dynamic = parts.allocation(
                &mut Work {
                    ctx,
                    fresh_empty_trees: false,
                },
                0,
            )?;
            let fee = reserve(
                ctx,
                add(size_of::<crate::manifest::Manifest>(), dynamic)?,
                maximum,
            )?;
            Ok(OwnedTickWorldManifest {
                value: Some(parts.build()),
                fee,
            })
        })
    }
    /// Visits actual retained storage only, never reserves an unknown source.
    pub fn visit_tick_world_manifest_drop_source(
        &mut self,
        source: &crate::manifest::Manifest,
        depth: usize,
    ) -> Result<()> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let _ = children::<true, _, _>(
                source,
                &mut Work {
                    ctx,
                    fresh_empty_trees: false,
                },
                depth,
            )?;
            Ok(())
        })
    }
}

#[cfg(test)]
#[path = "world_manifest_tests.rs"]
mod tests;
