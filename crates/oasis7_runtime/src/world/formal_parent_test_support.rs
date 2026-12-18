//! Test-only helper that constructs real, cryptographically-signed profile-2
//! `VerifiedFormalReadAnchorV1` anchors via `oasis7_formal_fixture_support` and
//! verifies `VerifiedFormalRetainedHistoryParentV1` through production `verify()`.
//! This retires the `oasis7_world_state/test-support` feature while keeping
//! `VerifiedFormalRetainedHistoryParentV1`'s private fields non-forgeable.
use crate::formal_retained_history::VerifiedFormalRetainedHistoryParentV1;
use oasis7_formal_fixture_support::{fixtures, snapshot::build_anchor_for_snapshot};
use oasis7_formal_protocol::controlled_authority::formal::FormalWorldIdentityV1;

pub(crate) fn verified_parent_for_snapshot(
    snapshot_cbor: &[u8],
) -> VerifiedFormalRetainedHistoryParentV1 {
    let world = FormalWorldIdentityV1 {
        world_id: "world".into(),
        chain_id: "chain".into(),
        genesis_digest: fixtures::h(8),
    };
    let anchor = build_anchor_for_snapshot(snapshot_cbor, world, 1);
    VerifiedFormalRetainedHistoryParentV1::verify(&anchor, snapshot_cbor).unwrap()
}

pub(crate) fn verified_parent_for_governance_snapshot(
    snapshot_cbor: &[u8],
    world: FormalWorldIdentityV1,
    position: u64,
) -> VerifiedFormalRetainedHistoryParentV1 {
    let anchor = build_anchor_for_snapshot(snapshot_cbor, world, position);
    VerifiedFormalRetainedHistoryParentV1::verify(&anchor, snapshot_cbor).unwrap()
}
