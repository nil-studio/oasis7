//! Data-codec vectors only; real authorization/World evidence belongs to the
//! independent multi-Node native tests. No fake private-exchange capability.
use super::*;
use oasis7_bft_protocol::{
    v2::BftScopeV2,
    v3::{BftBlockHeaderV3, actions_cbor_digest_v3},
};
use oasis7_consensus::tendermint_v3::{BftHeaderValueV3, FormalBftExecutionCommitmentV1};
fn h(n: u8) -> String {
    format!("{n:02x}").repeat(32)
}
pub(super) fn package() -> NodeBftPrivateCandidatePackageV3 {
    let c = FormalBftExecutionCommitmentV1 {
        domain: "oasis7.formal.bft.execution.v1".into(),
        schema_version: 1,
        profile: "bft".into(),
        profile_version: 1,
        activation_digest: h(1),
        scope: BftScopeV2 {
            world_id: "private-codec".into(),
            chain_id: "chain".into(),
            genesis_hash: h(2),
        },
        height: 9,
        parent_commit_ref: h(3),
        parent_tick: 8,
        parent_semantic_state_root: h(4),
        authority_epoch: 1,
        active_validator_set_hash: h(5),
        schedule_policy_hash: h(6),
        manifest_hash: h(7),
        post_manifest_hash: h(7),
        action_root: crate::compute_consensus_action_root(&[]).unwrap(),
        event_root: h(8),
        execution_state_root: h(9),
        state_root: h(10),
        projection_root: h(11),
        result_root: h(12),
        transition: None,
        transition_ref: None,
    };
    NodeBftPrivateCandidatePackageV3 {
        candidate: crate::NodeBftPrivateCandidateV3 {
            public_value: BftHeaderValueV3 {
                header: BftBlockHeaderV3 {
                    protocol_version: 3,
                    execution_commitment_hash: c.digest().unwrap(),
                    actions_cbor_digest: actions_cbor_digest_v3(&[0x80]).unwrap(),
                },
                execution_commitment: c,
            },
            actions_cbor: vec![0x80],
        },
        dependency_nodes: vec![],
    }
}
#[test]
fn private_package_compact_bytes_roundtrip_binds_exact_input() {
    let p = package();
    let b = super::package::encode_package(&p).unwrap();
    assert_eq!(super::package::decode_package(&b).unwrap(), p);
    let mut bad = p.clone();
    bad.candidate.actions_cbor.push(0);
    assert_private_exchange_err(
        &super::package::encode_package(&bad),
        "super::package::encode_package(&bad)",
    );
    let mut trailing = b;
    trailing.push(0);
    assert_private_exchange_err(
        &super::package::decode_package(&trailing),
        "super::package::decode_package(&trailing)",
    );
}
#[test]
fn private_decoder_declared_containers_are_checked_before_reservation() {
    for b in [
        vec![0x9b, 255, 255, 255, 255, 255, 255, 255, 255],
        vec![0xbb, 255, 255, 255, 255, 255, 255, 255, 255],
        vec![0x5b, 255, 255, 255, 255, 255, 255, 255, 255],
        vec![0x9f, 0xff],
    ] {
        assert_private_exchange_err(&wire::scan(&b, false), "wire::scan(&b, false)");
        assert_private_exchange_err(&wire::scan(&b, true), "wire::scan(&b, true)");
    }
    assert_private_exchange_err(
        &wire::decode_frame::<wire::Response>(&vec![0; 65537]),
        "wire::decode_frame::<wire::Response>(&vec![0; 65537])",
    );
    assert_private_exchange_err(
        &super::package::decode_package(&vec![0; wire::MAX_PACKAGE + 1]),
        "super::package::decode_package(&vec![0; wire::MAX_PACKAGE + 1])",
    );
}
#[test]
fn private_manifest_reply_is_not_package_data_or_unbounded_frame() {
    let manifest = wire::Manifest {
        package_digest: h(1),
        total_bytes: 16385,
        chunk_size: 16384,
        total_chunks: 2,
    };
    assert_eq!(manifest.operation().chunk_range(1).unwrap(), (16384, 1));
    assert_private_exchange_err(
        &manifest.operation().chunk_range(2),
        "manifest.operation().chunk_range(2)",
    );
    let reply = wire::Response {
        domain: wire::DOMAIN.into(),
        request_digest: h(2),
        manifest,
        chunk_index: None,
        chunk_hex: None,
        batch_bytes: None,
    };
    let b = wire::encode_frame(&reply).unwrap();
    let decoded: wire::Response = wire::decode_frame(&b).unwrap();
    assert!(decoded.chunk_hex.is_none());
    let mut reply = reply;
    reply.chunk_hex = Some("00".repeat(65536));
    assert_private_exchange_err(&wire::encode_frame(&reply), "wire::encode_frame(&reply)");
}

#[test]
fn private_package_paid_validation_retains_actions_after_raw_wire_drop_and_recovers_on_failure() {
    use super::package::{PaidPackageError, validate_paid};
    use oasis7_consensus::private_actions_budget_v3::DecodeError;
    use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};

    let action = crate::NodeConsensusAction::from_payload(1, "alice", vec![1, 2, 3, 4]).unwrap();
    let actions_cbor = serde_cbor::to_vec(&[&action]).unwrap();
    let mut p = package();
    p.candidate.public_value.execution_commitment.action_root =
        crate::compute_consensus_action_root(std::slice::from_ref(&action)).unwrap();
    p.candidate.public_value.header.execution_commitment_hash = p
        .candidate
        .public_value
        .execution_commitment
        .digest()
        .unwrap();
    p.candidate.public_value.header.actions_cbor_digest =
        actions_cbor_digest_v3(&actions_cbor).unwrap();
    p.candidate.actions_cbor = actions_cbor.clone();

    let action_fee = std::mem::size_of::<crate::NodeConsensusAction>()
        + action.submitter_player_id.len()
        + action.payload_cbor.len()
        + action.payload_hash.len();
    let work_limit = 4 * actions_cbor.len();

    // Foreign budget rejected without touching target pool.
    let foreign = MemoryBudget::new(64 * 1024, 0).unwrap();
    let pool = MemoryBudget::new(actions_cbor.capacity() + action_fee, 0).unwrap();
    let foreign_raw = foreign
        .reserve(actions_cbor.capacity(), MemoryClass::Ordinary)
        .unwrap()
        .retain(actions_cbor.clone());
    assert_eq!(
        validate_paid(
            &p.candidate.public_value,
            &foreign_raw,
            &p.dependency_nodes,
            &pool,
            &mut { work_limit },
            &mut || false,
        )
        .err(),
        Some(PaidPackageError::Actions(DecodeError::WrongOwner))
    );
    assert_eq!(pool.used(), 0);
    drop(foreign_raw);
    assert_eq!(foreign.used(), 0);

    // 1-byte pool shortfall rejected cleanly without leaking budget.
    let tight = MemoryBudget::new(actions_cbor.capacity() + action_fee - 1, 0).unwrap();
    let tight_raw = tight
        .reserve(actions_cbor.capacity(), MemoryClass::Ordinary)
        .unwrap()
        .retain(actions_cbor.clone());
    assert_eq!(
        validate_paid(
            &p.candidate.public_value,
            &tight_raw,
            &p.dependency_nodes,
            &tight,
            &mut { work_limit },
            &mut || false,
        )
        .err(),
        Some(PaidPackageError::Actions(DecodeError::Budget))
    );
    assert_eq!(tight.used(), tight_raw.reserved_bytes());
    drop(tight_raw);
    assert_eq!(tight.used(), 0);

    // Cancellation refunds decoded actions back to raw wire reservation.
    let raw = pool
        .reserve(actions_cbor.capacity(), MemoryClass::Ordinary)
        .unwrap()
        .retain(actions_cbor.clone());
    assert_eq!(
        validate_paid(
            &p.candidate.public_value,
            &raw,
            &p.dependency_nodes,
            &pool,
            &mut { work_limit },
            &mut || true,
        )
        .err(),
        Some(PaidPackageError::Actions(DecodeError::Cancelled))
    );
    assert_eq!(pool.used(), raw.reserved_bytes());

    // Tampered dependency node fails after decode and refunds decoded actions.
    let bad_deps = vec![(h(99), vec![0xff])];
    assert!(matches!(
        validate_paid(
            &p.candidate.public_value,
            &raw,
            &bad_deps,
            &pool,
            &mut { work_limit },
            &mut || false,
        ),
        Err(PaidPackageError::Dependency(_))
    ));
    assert_eq!(pool.used(), raw.reserved_bytes());

    // Success: dropping raw wire bytes keeps decoded actions covered under MemoryBudget.
    let paid = validate_paid(
        &p.candidate.public_value,
        &raw,
        &p.dependency_nodes,
        &pool,
        &mut { work_limit },
        &mut || false,
    )
    .unwrap();
    assert!(paid.uses_budget(&pool));
    assert_eq!(paid.reserved_bytes(), action_fee);
    assert_eq!(pool.used(), raw.reserved_bytes() + action_fee);
    drop(raw);
    assert_eq!(pool.used(), action_fee);
    assert_eq!(paid.actions(), std::slice::from_ref(&action));
    drop(paid);
    assert_eq!(pool.used(), 0);
}

fn assert_private_exchange_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
