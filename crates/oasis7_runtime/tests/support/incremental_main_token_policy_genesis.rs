use super::*;
#[allow(clippy::duplicate_mod)]
#[path = "incremental_scaling_and_genesis_harness.rs"]
mod scaling_harness;

#[test]
fn main_token_policy_genesis_limits_and_final_emit_cancellation_never_complete() {
    scaling_harness::run_genesis_limits_and_emit_cancellation(
        scaling_harness::GenesisLimitSpec {
            cells_limit: 101,
            cancel_emit_at: 16,
            physical: physical(),
            logical: logical(),
            limits: limits(),
        },
        || {
            let dir = Directory::new();
            let path = dir.0.join("producer");
            (dir, path)
        },
        |ctx, cells_remaining, on_emit| {
            let mut work = MainTokenPolicyWorkV1 {
                cells_remaining,
                max_pending_node_bytes: 2 << 20,
            };
            prepare_main_token_policy_genesis_v1(&source(), ctx, &mut work, &mut |_| on_emit())
        },
    );
}
