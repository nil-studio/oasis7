use unicode_normalization::UnicodeNormalization;
pub fn is_canonical_identifier(value: &str, max_bytes: usize) -> bool {
    !value.trim().is_empty()
        && value.len() <= max_bytes
        && !value.chars().any(char::is_control)
        && value.nfc().collect::<String>() == value
}
pub use oasis7_agent_api::world_cognition::finality_binding_is_legal;

use crate::control_page_cbor::{ControlPageContext, ControlPageError};
use oasis7_proto::memory_budget::ReservedValue;
use serde::Serialize;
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
    ctx.canonical_blake3(&(domain, value), Some(maximum))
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

#[test]
fn controlled_state_binding_matches_native_and_releases_its_budget() {
    use oasis7_formal_protocol::incremental_value::ValueIoBudget;
    use oasis7_proto::memory_budget::MemoryBudget;
    use oasis7_wasm_abi::CanonicalCborWorkV1;

    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = ValueIoBudget {
        nodes_remaining: 100_000,
        read_bytes_remaining: 1 << 20,
        write_bytes_remaining: 1 << 20,
    };
    let work = CanonicalCborWorkV1 {
        visits_remaining: 100_000,
        bytes_remaining: 1 << 20,
        max_depth: 64,
        max_map_keys: 1024,
        max_key_bytes: 1 << 16,
    };
    let mut ctx = ControlPageContext::new(&memory, &mut io, work, 100_000, || false).unwrap();
    let baseline = memory.used();
    let mut input = WorldStateHashInput {
        world_id: "world",
        branch_id: "branch",
        finality_epoch: 5,
        finality_block_hash: None,
        finality_status: "pending",
        logical_tick: 91,
        state_root: "state",
        reorg_epoch: 3,
        runtime_manifest_hash: "manifest",
    };
    for block in [None, Some("block")] {
        input.finality_block_hash = block;
        let expected = world_state_binding_digest_v1(
            "world", "branch", 5, block, "pending", 91, "state", 3, "manifest",
        );
        let digest = input.hash_with_control(4096, &mut ctx).unwrap();
        assert_eq!(&*digest, &expected);
        assert!(digest.uses_budget(&memory));
        assert!(memory.used() > baseline);
        drop(digest);
        assert_eq!(memory.used(), baseline);
    }
    assert!(input.hash_with_control(1, &mut ctx).is_err());
    assert!(ctx.is_poisoned());
    drop(ctx);
    assert_eq!(memory.used(), 0);

    // The wire fits and can be encoded twice. A 32 KiB input still needs
    // at least 512 BLAKE3 block visits, independently of CBOR encoding.
    let payload = "x".repeat(32 * 1024);
    let small_work = || CanonicalCborWorkV1 {
        visits_remaining: 256,
        bytes_remaining: 1 << 20,
        max_depth: 64,
        max_map_keys: 1024,
        max_key_bytes: 1 << 16,
    };
    let mut ctx =
        ControlPageContext::new(&memory, &mut io, small_work(), 100_000, || false).unwrap();
    drop(
        ctx.canonical_bytes(&("test", payload.as_str()), 65536)
            .unwrap(),
    );
    drop(ctx);
    let mut ctx =
        ControlPageContext::new(&memory, &mut io, small_work(), 100_000, || false).unwrap();
    assert!(cognition_digest_with_control("test", payload.as_str(), 65536, &mut ctx).is_err());
    assert!(ctx.is_poisoned());
    drop(ctx);
    assert_eq!(memory.used(), 0);
}
