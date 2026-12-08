//! The sole opaque owner's durable session view, under its actual parent pool.
//! This delegates every semantic check/error order to the original World method.
use super::*;
use crate::stage_s1::host_contract::SessionAuthorityView;
use crate::world::effect_event_stage::StageError;
use crate::world::paged_effects::stage_error;
use oasis7_proto::orthogonal_intent::SESSION_CERT_DOMAIN;

// Original SessionDelegationCert::payload requested Vec layout on qualified
// Rust 1.96: domain.to_vec(28), extend world16 ->56, actor32 ->112,
// session32+epoch4 exactly fills112, next u64 ->224. Final length144.
// The peak realloc keeps the old112 and new224 allocations simultaneously.
const CERT_PAYLOAD_PEAK: usize = 112 + 224;
const MAX_DENY_REASON: usize = "session world differs from canonical World".len();
impl<R> PagedActionWorld<R> {
    /// Fixed DATA only; no World reference, candidate or publication authority.
    /// This is current durable authority, not an ordered-batch prefix decision.
    pub fn stage_s1_session_authority<C: FnMut() -> bool>(
        &self,
        world_id: [u8; 16],
        actor: [u8; 32],
        current_tick: u64,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<SessionAuthorityView>, PagedActionError> {
        // Fatal scope/work/allocation failures latch this same context. An
        // ordinary original World denial remains a paid nested business result.
        ctx.contribute(|ctx| {
            let state = self.state();
            if !state.memory.same_pool(ctx.memory_budget()) {
                return Err(PagedActionError::Invalid("session authority parent pool"));
            }
            ctx.qualify_owned_control_allocations()?;
            if SESSION_CERT_DOMAIN.len() != 28 {
                return Err(PagedActionError::Invalid(
                    "session certificate allocation layout",
                ));
            }
            let world = &state.world;
            let manifest = &world.chain_resource_manifest;
            let identity = manifest
                .world_id
                .len()
                .checked_add(manifest.genesis_ref.as_ref().map_or(0, String::len))
                .and_then(|n| n.checked_add(16))
                .ok_or(PagedActionError::Invalid("session identity work size"))?;
            ctx.charge_work(2, identity as u64)?;
            let rows = world.capability_revocation_state.session_delegations.len();
            // Qualified BTree degree6 has at most11 keys/node. Binary height is a
            // conservative upper bound; all key comparisons are fixed64-byte hex.
            let height = usize::BITS - (rows.saturating_add(1)).leading_zeros();
            let comparisons = 11u64 * u64::from(height.max(1));
            ctx.charge_work(comparisons, comparisons * 128)?;
            // Actor key: read32, write64 lowercase bytes, read64 for UTF-8; two
            // usize metadata reads cover row count and the qualified height bound.
            ctx.charge_work(32 + 64 + 2, (32 + 64 + 64 + 2 * size_of::<usize>()) as u64)?;
            // Conservative closed logical touches: decoding each fixed wire byte
            // up to four times (wire/array/scalar copies), payload source+destination
            // 2*144, realloc read+write 2*(28+56+112), strict verification key32 /
            // signature64 / message144, and the stored certificate digest208.
            ctx.charge_work(
                3,
                (4 * 208 + 2 * 144 + 2 * (28 + 56 + 112) + 32 + 64 + 144 + 208) as u64,
            )?;
            // Fixed scalar comparisons and projection copies are bounded by four
            // complete authority-view layouts; diagnostics copy source+destination.
            ctx.charge_work(4, 4 * size_of::<SessionAuthorityView>() as u64)?;
            ctx.charge_work(1, 2 * MAX_DENY_REASON as u64)?;
            let memory = ctx.memory_budget();
            let _certificate = memory.reserve(CERT_PAYLOAD_PEAK, MemoryClass::Ordinary)?;
            let mut diagnostic = memory.reserve(
                size_of::<crate::WorldError>() + MAX_DENY_REASON,
                MemoryClass::Ordinary,
            )?;
            match world.stage_s1_session_authority(world_id, actor, current_tick) {
                Ok(view) => Ok(Ok(view)),
                Err(error) => {
                    // These six original authority deny paths each own exactly one
                    // String. Keep its actual capacity plus enum fee until it dies.
                    let capacity = match &error {
                        crate::WorldError::CapabilityAuthorizationDenied { reason } => {
                            reason.capacity()
                        }
                        _ => {
                            return Err(PagedActionError::Invalid(
                                "unexpected session authority diagnostic",
                            ));
                        }
                    };
                    let fee = diagnostic
                        .split(size_of::<crate::WorldError>() + capacity)
                        .map_err(PagedActionError::Invalid)?;
                    Ok(Err(stage_error(StageError::PaidWorld { error, _fee: fee })))
                }
            }
        })?
    }
}

#[cfg(test)]
#[path = "paged_session_authority_tests.rs"]
mod tests;
