//! Public-wire page budgeting vectors; these do not attest quorum or execution.
use super::*;
use oasis7_bft_protocol::{
    v2::BftScopeV2,
    v3::{
        BftBlockHeaderV3, BftHeaderCommitCertificateV3, BftProposalHeaderV3,
        BftValidRoundEvidenceV3, BftVotePhaseV3, BftVoteV3, BftVoteValueV3,
    },
};
fn hash(n: u8) -> String {
    format!("{n:02x}").repeat(32)
}
fn large_page(
    count: u64,
) -> (
    BftPeerContextV3,
    BftPeerHistoryRequestV3,
    Vec<FormalBftCertifiedHeaderV3>,
) {
    page_with_vote_count(count, 256)
}
fn page_with_vote_count(
    count: u64,
    votes_per_phase: usize,
) -> (
    BftPeerContextV3,
    BftPeerHistoryRequestV3,
    Vec<FormalBftCertifiedHeaderV3>,
) {
    let scope = BftScopeV2 {
        world_id: "w".repeat(256),
        chain_id: "c".repeat(256),
        genesis_hash: hash(1),
    };
    let context = BftPeerContextV3 {
        scope: scope.clone(),
        activation_digest: hash(2),
        target_digest: hash(3),
    };
    let request = BftPeerHistoryRequestV3 {
        nonce: hash(4),
        after_height: 8,
        after_header_id: hash(5),
        max_entries: 64,
    };
    let key_hex = hex::encode(
        ed25519_dalek::SigningKey::from_bytes(&[18; 32])
            .verifying_key()
            .to_bytes(),
    );
    let mut parent = request.after_header_id.clone();
    let mut certificates = Vec::new();
    for height in 9..9 + count {
        let commitment = FormalBftExecutionCommitmentV1 {
            domain: "oasis7.formal.bft.execution.v1".into(),
            schema_version: 1,
            profile: "bft".into(),
            profile_version: 1,
            activation_digest: context.activation_digest.clone(),
            scope: scope.clone(),
            height,
            parent_tick: height - 1,
            parent_commit_ref: parent,
            parent_semantic_state_root: hash(6),
            authority_epoch: 1,
            active_validator_set_hash: hash(7),
            schedule_policy_hash: hash(8),
            manifest_hash: hash(9),
            post_manifest_hash: hash(10),
            action_root: hash(11),
            event_root: hash(12),
            execution_state_root: hash(13),
            state_root: hash(14),
            projection_root: hash(15),
            result_root: hash(16),
            transition: None,
            transition_ref: None,
        };
        let header = BftBlockHeaderV3 {
            protocol_version: 3,
            execution_commitment_hash: commitment.digest().unwrap(),
            actions_cbor_digest: hash(17),
        };
        parent = header.block_id().unwrap();
        let original = BftProposalHeaderV3 {
            protocol_version: 3,
            scope: scope.clone(),
            height,
            round: 0,
            active_validator_set_hash: hash(7),
            schedule_policy_hash: hash(8),
            proposer_id: "p".repeat(256),
            block_id: parent.clone(),
            valid_round: None,
            public_key_hex: key_hex.clone(),
            signature_hex: "00".repeat(64),
        };
        let votes = |round, phase| {
            (0..votes_per_phase)
                .map(|id| BftVoteV3 {
                    protocol_version: 3,
                    scope: scope.clone(),
                    height,
                    round,
                    phase,
                    active_validator_set_hash: hash(7),
                    schedule_policy_hash: hash(8),
                    value: BftVoteValueV3::Block {
                        block_id: parent.clone(),
                    },
                    validator_id: format!("{id:03}{}", "v".repeat(253)),
                    public_key_hex: key_hex.clone(),
                    signature_hex: "00".repeat(64),
                })
                .collect()
        };
        let evidence = BftValidRoundEvidenceV3 {
            proposal: original.clone(),
            prevotes: votes(0, BftVotePhaseV3::Prevote),
        };
        let mut proposal = original;
        proposal.round = 1;
        proposal.valid_round = Some(0);
        certificates.push(
            FormalBftCertifiedHeaderV3::new(
                BftHeaderCommitCertificateV3 {
                    proposal,
                    valid_round_evidence: Some(evidence),
                    precommits: votes(1, BftVotePhaseV3::Precommit),
                },
                header,
                commitment,
            )
            .unwrap(),
        );
    }
    (context, request, certificates)
}
#[test]
fn history_page_is_an_encodable_maximal_contiguous_prefix_under_the_real_wire_budget() {
    let (context, request, certificates) = large_page(64);
    let whole = BftPublicPeerMessageV3::HistoryReply(BftPeerHistoryReplyV3 {
        request: request.clone(),
        certificates: certificates.clone(),
    });
    assert_bft_v3_worker_peer_err(
        &encode_bft_public_peer_message_v3(&context, &whole),
        "64 individually valid large certificates must exceed the real 16MiB page budget",
    );
    let reply = bounded_history_reply(&context, request.clone(), certificates.clone()).unwrap();
    assert!(!reply.certificates.is_empty() && reply.certificates.len() < certificates.len());
    assert_eq!(reply.request, request);
    assert_eq!(reply.certificates, certificates[..reply.certificates.len()]);
    reply.validate_for_request(&request).unwrap();
    let bytes = encode_bft_public_peer_message_v3(
        &context,
        &BftPublicPeerMessageV3::HistoryReply(reply.clone()),
    )
    .unwrap();
    assert_eq!(
        decode_bft_public_peer_message_v3(&bytes, &context).unwrap(),
        BftPublicPeerMessageV3::HistoryReply(reply.clone())
    );
    let too_many = BftPublicPeerMessageV3::HistoryReply(BftPeerHistoryReplyV3 {
        request,
        certificates: certificates[..reply.certificates.len() + 1].to_vec(),
    });
    assert_bft_v3_worker_peer_err(
        &encode_bft_public_peer_message_v3(&context, &too_many),
        "the selected prefix is maximal, not merely an arbitrary small page",
    );
}
#[test]
fn original_history_request_deadline_covers_the_maximum_paced_page_without_renewal() {
    let started = Instant::now();
    // Public transport uses 16KiB chunks and 75ms pacing; 16MiB needs ~77s.
    let paced_page =
        Duration::from_millis((BFT_PUBLIC_PEER_MAX_BYTES_V3 as u64).div_ceil(16 * 1024) * 75);
    let request = BftPeerHistoryRequestV3 {
        nonce: hash(1),
        after_height: 8,
        after_header_id: hash(2),
        max_entries: 64,
    };
    let outstanding = HistoryRequest {
        peer: "peer".into(),
        request,
        deadline: started + HISTORY_RESPONSE_TIMEOUT,
    };
    assert!(paced_page > Duration::from_secs(5));
    assert!(outstanding.deadline > started + paced_page);
    assert_eq!(
        outstanding.deadline.duration_since(started),
        Duration::from_secs(120)
    );
    // A late chunk uses this same deadline; neither polling nor peer retries
    // are allowed to turn its already elapsed time into a new window.
    assert!(started + Duration::from_secs(121) >= outstanding.deadline);
}

#[test]
fn local_slot_echoes_never_become_external_events_but_commits_remain_admissible() {
    let (_, _, mut page) = large_page(1);
    let certificate = page.remove(0);
    let vote = certificate.certificate.precommits[0].clone();
    let local = vote.validator_id.clone();
    assert!(is_local_echo(
        &BftPublicPeerMessageV3::Vote(Box::new(vote)),
        &local
    ));
    assert!(!is_local_echo(
        &BftPublicPeerMessageV3::Commit(Box::new(certificate.clone())),
        &certificate.certificate.proposal.proposer_id
    ));
    let proposal = BftPublicProposalV3 {
        header: certificate.certificate.proposal.clone(),
        block: BftHeaderValueV3 {
            header: certificate.header,
            execution_commitment: certificate.execution_commitment,
        },
        valid_round_evidence: certificate.certificate.valid_round_evidence,
    };
    let proposer = proposal.header.proposer_id.clone();
    assert!(is_local_echo(
        &BftPublicPeerMessageV3::Proposal(Box::new(proposal.clone())),
        &proposer
    ));
    assert!(!is_local_echo(
        &BftPublicPeerMessageV3::Proposal(Box::new(proposal)),
        "another-validator"
    ));
}

#[test]
fn a_hostile_fetch_route_cannot_consume_another_configured_peers_share() {
    let configured = vec!["noise-a".into(), "noise-b".into()];
    let mut budget = FetchBudget::default();
    for value in 0..16 {
        for _ in 0..4 {
            assert!(budget.reserve(&configured, "noise-a", &hash(value)));
        }
        assert!(!budget.reserve(&configured, "noise-a", &hash(value)));
    }
    assert!(!budget.reserve(&configured, "noise-a", &hash(90)));
    assert!(!budget.reserve(&configured, "unconfigured-noise", &hash(90)));
    assert!(
        budget.reserve(&configured, "noise-b", &hash(0)),
        "B can fetch the same QC after A exhausted its share"
    );
    assert_eq!(budget.peers.get("noise-a"), Some(&64));
    assert_eq!(budget.peers.get("noise-b"), Some(&1));
}

#[test]
fn only_unreserved_vote_effects_at_retired_positions_are_discarded() {
    let intent = BftVoteIntentV3 {
        height: 9,
        round: 0,
        phase: BftVotePhaseV3::Prevote,
        value: BftVoteValueV3::Nil,
        validator_id: "local".into(),
        schedule_policy_hash: hash(1),
    };
    assert!(retired_unreserved_vote(&intent, 9, 1, None));
    assert!(retired_unreserved_vote(&intent, 10, 0, None));
    assert!(!retired_unreserved_vote(&intent, 9, 0, None));
    assert!(
        !retired_unreserved_vote(&intent, 9, 1, Some(&intent)),
        "a protected original decision must never be silently dropped"
    );
}

fn assert_bft_v3_worker_peer_err<T, E: std::fmt::Debug>(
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

#[test]
fn remaining_history_request_capacity_saturates_at_and_above_page_limit() {
    assert_eq!(remaining_history_request_capacity(0), 64);
    assert_eq!(remaining_history_request_capacity(63), 1);
    assert_eq!(remaining_history_request_capacity(64), 0);
    assert_eq!(remaining_history_request_capacity(65), 0);
    assert_eq!(remaining_history_request_capacity(usize::MAX), 0);
}

#[test]
fn bounded_history_reply_handles_empty_invalid_first_and_interior_invalid_certificates() {
    let (context, request, page) = page_with_vote_count(4, 1);

    let empty = bounded_history_reply(&context, request.clone(), Vec::new()).unwrap();
    assert!(empty.certificates.is_empty());
    assert!(
        encode_bft_public_peer_message_v3(&context, &BftPublicPeerMessageV3::HistoryReply(empty))
            .is_ok()
    );

    let wrong_anchor = bounded_history_reply(&context, request.clone(), vec![page[1].clone()]);
    assert_bft_v3_worker_peer_err(&wrong_anchor, "non-anchored first history certificate");

    let mut interior_gap = page;
    interior_gap.remove(2);
    let fallback = bounded_history_reply(&context, request, interior_gap).unwrap();
    assert_eq!(fallback.certificates.len(), 2);
    assert_eq!(fallback.certificates[0].execution_commitment.height, 9);
    assert_eq!(fallback.certificates[1].execution_commitment.height, 10);
    assert!(
        encode_bft_public_peer_message_v3(
            &context,
            &BftPublicPeerMessageV3::HistoryReply(fallback)
        )
        .is_ok()
    );
}

#[test]
fn select_bounded_history_prefix_len_matches_exact_cbor_framing_across_array_header_boundary() {
    let (context, request, page) = page_with_vote_count(25, 1);
    let first_frame = encode_bft_public_peer_message_v3(
        &context,
        &BftPublicPeerMessageV3::HistoryReply(BftPeerHistoryReplyV3 {
            request: request.clone(),
            certificates: page[..1].to_vec(),
        }),
    )
    .unwrap();
    let (_, first_raw_len) = canonical_certificate_wire_lengths(&page[0]).unwrap();

    for count in [1usize, 23, 24, 25] {
        let prefix = page[..count].to_vec();
        let actual_history_bytes = oasis7_cas::to_canonical_cbor(&prefix).unwrap().len();
        let actual_frame_bytes = encode_bft_public_peer_message_v3(
            &context,
            &BftPublicPeerMessageV3::HistoryReply(BftPeerHistoryReplyV3 {
                request: request.clone(),
                certificates: prefix,
            }),
        )
        .unwrap()
        .len();
        let (selected, projected_history_bytes, projected_frame_bytes) =
            select_bounded_history_prefix_len(
                first_frame.len(),
                first_raw_len,
                page[1..count]
                    .iter()
                    .map(canonical_certificate_wire_lengths),
                BFT_PUBLIC_PEER_MAX_CERTIFICATE_BYTES_V3,
                BFT_PUBLIC_PEER_MAX_HISTORY_BYTES_V3,
                BFT_PUBLIC_PEER_MAX_BYTES_V3,
            )
            .unwrap();
        assert_eq!(selected, count);
        assert_eq!(projected_history_bytes, actual_history_bytes);
        assert_eq!(projected_frame_bytes, actual_frame_bytes);
    }

    let prefix_24 = page[..24].to_vec();
    let exact_24_history_bytes = oasis7_cas::to_canonical_cbor(&prefix_24).unwrap().len();
    let exact_24_frame_bytes = encode_bft_public_peer_message_v3(
        &context,
        &BftPublicPeerMessageV3::HistoryReply(BftPeerHistoryReplyV3 {
            request,
            certificates: prefix_24,
        }),
    )
    .unwrap()
    .len();

    let (selected_exact, _, _) = select_bounded_history_prefix_len(
        first_frame.len(),
        first_raw_len,
        page[1..25].iter().map(canonical_certificate_wire_lengths),
        BFT_PUBLIC_PEER_MAX_CERTIFICATE_BYTES_V3,
        exact_24_history_bytes,
        exact_24_frame_bytes,
    )
    .unwrap();
    assert_eq!(
        selected_exact, 24,
        "zero-slack 24-entry reply must not under-select due to 3-byte self-describe tag drift"
    );

    let (selected_minus_one, _, _) = select_bounded_history_prefix_len(
        first_frame.len(),
        first_raw_len,
        page[1..25].iter().map(canonical_certificate_wire_lengths),
        BFT_PUBLIC_PEER_MAX_CERTIFICATE_BYTES_V3,
        exact_24_history_bytes - 1,
        exact_24_frame_bytes,
    )
    .unwrap();
    assert_eq!(selected_minus_one, 23);
}
