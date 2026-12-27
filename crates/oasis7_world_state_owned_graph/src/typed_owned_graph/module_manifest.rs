//! Concrete manifest DATA consumers of the existing generated physical graph.
//! Neither a visit nor a clone establishes active-module or hash provenance.
use super::*;

/// A complete manifest copy; its value always drops before its reservation.
pub struct OwnedTickModuleManifest {
    value: oasis7_wasm_abi::ModuleManifest,
    _fee: MemoryReservation,
}
impl OwnedTickModuleManifest {
    pub fn manifest(&self) -> &oasis7_wasm_abi::ModuleManifest {
        &self.value
    }
}
fn visit_hash_source<T: Graph, C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    source: &T,
    depth: usize,
) -> Result<()> {
    ctx.qualify_owned_control_allocations()?;
    // This is an existing graph, not a new clone. Capacity and conservative
    // empty-tree backing remain represented by retained mode. The calculated
    // bytes are deliberately not exposed: visiting cannot mint source funding.
    let _ = children::<true, _, _>(
        source,
        &mut Work {
            ctx,
            fresh_empty_trees: false,
        },
        depth,
    )?;
    Ok(())
}
impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    /// Keep the actual active-manifest source owner alive until this paid copy
    /// is complete. This copies DATA, not registration or active-module rights.
    pub fn clone_tick_module_manifest_graph(
        &mut self,
        source: &oasis7_wasm_abi::ModuleManifest,
        maximum: usize,
    ) -> Result<OwnedTickModuleManifest> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let bytes = add(
                size_of::<oasis7_wasm_abi::ModuleManifest>(),
                children::<false, _, _>(
                    source,
                    &mut Work {
                        ctx,
                        fresh_empty_trees: false,
                    },
                    0,
                )?,
            )?;
            let fee = reserve(ctx, bytes, maximum)?;
            Ok(OwnedTickModuleManifest {
                value: source.clone(),
                _fee: fee,
            })
        })
    }
    /// Charge complete physical traversal of the already funded world manifest
    /// before the original JSON hash stream. The caller retains its real source
    /// owner; JSON hashing, output/error admission and authority remain separate.
    pub fn visit_tick_world_manifest_hash_source(
        &mut self,
        source: &crate::manifest::Manifest,
        depth: usize,
    ) -> Result<()> {
        self.run(|ctx| visit_hash_source(ctx, source, depth))
    }
    /// Same concrete source traversal for the original typed module manifest.
    /// There is intentionally no public generic Serialize/Graph qualification.
    pub fn visit_tick_module_manifest_hash_source(
        &mut self,
        source: &oasis7_wasm_abi::ModuleManifest,
        depth: usize,
    ) -> Result<()> {
        self.run(|ctx| visit_hash_source(ctx, source, depth))
    }
}
#[cfg(test)]
#[path = "module_manifest_tests.rs"]
mod tests;
