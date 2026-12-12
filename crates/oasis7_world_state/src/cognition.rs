use unicode_normalization::UnicodeNormalization;
pub fn is_canonical_identifier(value: &str, max_bytes: usize) -> bool {
    !value.trim().is_empty()
        && value.len() <= max_bytes
        && !value.chars().any(char::is_control)
        && value.nfc().collect::<String>() == value
}
pub use oasis7_agent_api::world_cognition::finality_binding_is_legal;

use crate::control_page_cbor::{ControlPageContext, ControlPageError};
use oasis7_proto::memory_budget::{MemoryClass, ReservedValue};
use serde::Serialize;
use std::fmt::Write;
const WORLD_STATE_HASH_DOMAIN_V1: &str = "oasis7.runtime.world-state.v1";
#[derive(Debug, Serialize)]
pub struct WorldStateHashInput<'a> {
    pub world_id: &'a str,
    pub branch_id: &'a str,
    pub finality_epoch: u64,
    pub finality_block_hash: Option<&'a str>,
    pub finality_status: &'a str,
    pub logical_tick: u64,
    pub state_root: &'a str,
    pub reorg_epoch: u64,
    pub runtime_manifest_hash: &'a str,
}
fn h_v1<T: Serialize>(domain: &str, payload: &T) -> String {
    let bytes = oasis7_wasm_abi::encode_canonical_cbor(&(domain, payload))
        .expect("cognition identity payload must be canonicalizable");
    format!("blake3:{}", blake3::hash(&bytes))
}
impl WorldStateHashInput<'_> {
    // dark: #8600 supplies the latest Tick prefix hashes and runtime clock.
    pub fn hash_with_control<C: FnMut() -> bool>(
        &self,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ReservedValue<String>, ControlPageError> {
        cognition_digest_with_control(WORLD_STATE_HASH_DOMAIN_V1, self, maximum, ctx)
    }
}

/// Bound the original CBOR preimage, BLAKE3 work and retained digest together.
// dark: #8600 uses this digest form for the current manifest and state.
pub fn cognition_digest_with_control<T: Serialize + ?Sized, C: FnMut() -> bool>(
    domain: &str,
    value: &T,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ReservedValue<String>, ControlPageError> {
    ctx.contribute(|ctx| {
        let bytes = ctx.canonical_bytes(&(domain, value), maximum)?;
        const DIGEST_BYTES: usize = "blake3:".len() + 64;
        ctx.charge_work(1, (bytes.len() + DIGEST_BYTES) as u64)?;
        let fee = ctx
            .memory_budget()
            .reserve(size_of::<String>() + DIGEST_BYTES, MemoryClass::Ordinary)?;
        let mut digest = String::with_capacity(DIGEST_BYTES);
        write!(&mut digest, "blake3:{}", blake3::hash(&bytes)).expect("String writes cannot fail");
        Ok(fee.retain(digest))
    })
}

#[expect(
    clippy::too_many_arguments,
    reason = "This hash preimage is a stable replay/persistence contract; grouping fields would change call-site/API shape."
)]
pub fn world_state_binding_digest_v1(
    world_id: &str,
    branch_id: &str,
    finality_epoch: u64,
    finality_block_hash: Option<&str>,
    finality_status: &str,
    logical_tick: u64,
    state_root: &str,
    reorg_epoch: u64,
    runtime_manifest_hash: &str,
) -> String {
    h_v1(
        WORLD_STATE_HASH_DOMAIN_V1,
        &WorldStateHashInput {
            world_id,
            branch_id,
            finality_epoch,
            finality_block_hash,
            finality_status,
            logical_tick,
            state_root,
            reorg_epoch,
            runtime_manifest_hash,
        },
    )
}
