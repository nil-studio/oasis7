use super::*;

fn sample_valid_world_head_proof() -> WorldHeadProofV1 {
    sample_world_head_proof()
}

fn base_args() -> Args {
    Args {
        proof_path: PathBuf::new(),
        proof_window_path: None,
        state_receipt_proof_path: None,
        finality_proof_path: None,
        format: InputFormat::Cbor,
        expect_hash: None,
        proof_ref: None,
        expect_world_id: None,
        expect_height: None,
        expect_from_height: None,
        expect_to_height: None,
        expect_anchor_hash: None,
        expect_governance_set_hash: None,
        write_sample_json: None,
        write_sample_window_json: None,
        write_sample_state_receipt_json: None,
        write_sample_finality_json: None,
        emit_json: true,
    }
}

fn write_json(path: &Path, value: &impl Serialize) {
    fs::write(
        path,
        serde_json::to_vec_pretty(value).expect("encode json fixture"),
    )
    .expect("write json fixture");
}

fn write_window_fixture(
    label: &str,
    proofs: &[WorldHeadProofV1],
    observed_head: Option<&WorldHeadProofV1>,
) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "oasis7-proof-window-{label}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create proof window temp dir");
    let mut entries = Vec::new();
    for (index, proof) in proofs.iter().enumerate() {
        let proof_path = dir.join(format!("proof-{index}.json"));
        write_json(&proof_path, proof);
        entries.push(json!({
            "proof": proof_path.file_name().expect("proof file name").to_string_lossy(),
            "proof_ref": format!("proof-ref-{}", proof.height),
            "format": "json",
            "expect_hash": proof.proof_hash().expect("proof hash")
        }));
    }
    let observed = observed_head.map(|proof| {
        json!({
            "height": proof.height,
            "block_hash": proof.head.block_hash,
            "state_root": proof.head.state_root
        })
    });
    let window_path = dir.join("window.json");
    let manifest = json!({
        "schema_version": "oasis7.world_head_proof_window.v1",
        "window_id": label,
        "world_id": "world-a",
        "from_height": proofs.first().expect("first proof").height,
        "to_height": proofs.last().expect("last proof").height,
        "trusted_anchor": {
            "height": proofs.first().expect("first proof").height - 1,
            "block_hash": proofs.first().expect("first proof").block.prev_block_hash,
            "state_root": "trusted-anchor-state-root"
        },
        "proofs": entries,
        "observed_head": observed
    });
    write_json(&window_path, &manifest);
    window_path
}

fn read_json(path: &Path) -> serde_json::Value {
    serde_json::from_slice(&fs::read(path).expect("read json fixture"))
        .expect("decode json fixture")
}

fn rewrite_json(path: &Path, value: &serde_json::Value) {
    fs::write(
        path,
        serde_json::to_vec_pretty(value).expect("encode rewritten json fixture"),
    )
    .expect("rewrite json fixture");
}

fn sample_proof_window() -> Vec<WorldHeadProofV1> {
    sample_world_head_proof_window()
}

fn refresh_proof_block_hash(proof: &mut WorldHeadProofV1) {
    let block_hash = canonical_blake3_hex(&proof.block);
    proof.head.block_hash = block_hash.clone();
    proof.execution.node_block_hash = block_hash;
}

#[test]
fn verifies_valid_json_proof_and_expectations() {
    let proof = sample_valid_world_head_proof();
    let proof_hash = proof.proof_hash().expect("proof hash");
    let proof_path = std::env::temp_dir().join(format!(
        "oasis7-world-head-proof-{}-valid.json",
        std::process::id()
    ));
    fs::write(
        &proof_path,
        serde_json::to_vec_pretty(&proof).expect("encode proof json"),
    )
    .expect("write proof");
    let summary = verify(Args {
        proof_path: proof_path.clone(),
        format: InputFormat::Json,
        expect_hash: Some(proof_hash.clone()),
        proof_ref: Some("proof-ref-42".to_string()),
        expect_world_id: Some("world-a".to_string()),
        expect_height: Some(42),
        ..base_args()
    })
    .expect("verify proof");
    let _ = fs::remove_file(&proof_path);
    assert_eq!(summary["status"], "pass");
    assert_eq!(summary["proof_hash"], proof_hash);
    assert_eq!(summary["proof_ref"], "proof-ref-42");
    assert_eq!(
        summary["claim_boundary"],
        WORLD_HEAD_PROOF_CLAIM_BOUNDARY_V1
    );
}

#[test]
fn rejects_hash_mismatch() {
    let proof = sample_valid_world_head_proof();
    let proof_path = std::env::temp_dir().join(format!(
        "oasis7-world-head-proof-{}-hash-mismatch.cbor",
        std::process::id()
    ));
    fs::write(
        &proof_path,
        serde_cbor::to_vec(&proof).expect("encode proof cbor"),
    )
    .expect("write proof");
    let err = verify(Args {
        proof_path: proof_path.clone(),
        format: InputFormat::Cbor,
        expect_hash: Some("wrong-hash".to_string()),
        ..base_args()
    })
    .expect_err("hash mismatch");
    let _ = fs::remove_file(&proof_path);
    assert!(err.contains("proof hash mismatch"), "{err}");
}

#[test]
fn rejects_contract_tamper() {
    let mut proof = sample_valid_world_head_proof();
    proof.execution.execution_state_root = "wrong-state-root".to_string();
    let proof_path = std::env::temp_dir().join(format!(
        "oasis7-world-head-proof-{}-tamper.json",
        std::process::id()
    ));
    fs::write(
        &proof_path,
        serde_json::to_vec_pretty(&proof).expect("encode proof json"),
    )
    .expect("write proof");
    let err = verify(Args {
        proof_path: proof_path.clone(),
        format: InputFormat::Json,
        ..base_args()
    })
    .expect_err("tamper rejected");
    let _ = fs::remove_file(&proof_path);
    assert!(err.contains("execution state_root mismatch"), "{err}");
}

#[test]
fn verifies_valid_state_receipt_json_proof_and_expectations() {
    let proof = sample_world_state_receipt_proof();
    let proof_hash = proof.proof_hash().expect("proof hash");
    let proof_path = std::env::temp_dir().join(format!(
        "oasis7-state-receipt-proof-{}-valid.json",
        std::process::id()
    ));
    write_json(&proof_path, &proof);
    let summary = verify(Args {
        proof_path: PathBuf::new(),
        state_receipt_proof_path: Some(proof_path.clone()),
        format: InputFormat::Json,
        expect_hash: Some(proof_hash.clone()),
        proof_ref: Some("state-receipt-proof-ref-42".to_string()),
        expect_world_id: Some("world-a".to_string()),
        expect_height: Some(42),
        ..base_args()
    })
    .expect("verify state receipt proof");
    let _ = fs::remove_file(&proof_path);
    assert_eq!(summary["status"], "pass");
    assert_eq!(summary["proof_contract"], "WorldStateReceiptProofV1");
    assert_eq!(summary["proof_hash"], proof_hash);
    assert_eq!(summary["proof_ref"], "state-receipt-proof-ref-42");
    assert_eq!(
        summary["claim_boundary"],
        WORLD_STATE_RECEIPT_PROOF_CLAIM_BOUNDARY_V1
    );
}

#[test]
fn rejects_state_receipt_hash_mismatch() {
    let proof = sample_world_state_receipt_proof();
    let proof_path = std::env::temp_dir().join(format!(
        "oasis7-state-receipt-proof-{}-hash-mismatch.cbor",
        std::process::id()
    ));
    fs::write(
        &proof_path,
        serde_cbor::to_vec(&proof).expect("encode state receipt proof cbor"),
    )
    .expect("write proof");
    let err = verify(Args {
        proof_path: PathBuf::new(),
        state_receipt_proof_path: Some(proof_path.clone()),
        format: InputFormat::Cbor,
        expect_hash: Some("wrong-hash".to_string()),
        ..base_args()
    })
    .expect_err("hash mismatch");
    let _ = fs::remove_file(&proof_path);
    assert!(err.contains("state receipt proof hash mismatch"), "{err}");
}

#[test]
fn rejects_state_receipt_root_tamper() {
    let mut proof = sample_world_state_receipt_proof();
    proof.root_hash = "wrong-root".to_string();
    let proof_path = std::env::temp_dir().join(format!(
        "oasis7-state-receipt-proof-{}-root-tamper.json",
        std::process::id()
    ));
    write_json(&proof_path, &proof);
    let err = verify(Args {
        proof_path: PathBuf::new(),
        state_receipt_proof_path: Some(proof_path.clone()),
        format: InputFormat::Json,
        ..base_args()
    })
    .expect_err("root tamper rejected");
    let _ = fs::remove_file(&proof_path);
    assert!(err.contains("root hash mismatch"), "{err}");
}

#[test]
fn verifies_valid_finality_json_proof_and_expectations() {
    let proof = sample_world_finality_proof();
    let proof_hash = proof.proof_hash().expect("proof hash");
    let proof_path = std::env::temp_dir().join(format!(
        "oasis7-finality-proof-{}-valid.json",
        std::process::id()
    ));
    write_json(&proof_path, &proof);
    let summary = verify(Args {
        proof_path: PathBuf::new(),
        finality_proof_path: Some(proof_path.clone()),
        format: InputFormat::Json,
        expect_hash: Some(proof_hash.clone()),
        proof_ref: Some("finality-proof-ref-42".to_string()),
        expect_world_id: Some("world-a".to_string()),
        expect_height: Some(42),
        ..base_args()
    })
    .expect("verify finality proof");
    let _ = fs::remove_file(&proof_path);
    assert_eq!(summary["status"], "pass");
    assert_eq!(summary["verifier_mode"], "validator_set_finality");
    assert_eq!(summary["proof_contract"], "WorldFinalityProofV1");
    assert_eq!(summary["proof_hash"], proof_hash);
    assert_eq!(summary["proof_ref"], "finality-proof-ref-42");
    assert_eq!(
        summary["claim_boundary"],
        WORLD_FINALITY_PROOF_CLAIM_BOUNDARY_V1
    );
    assert_eq!(summary["validator_set"]["validator_count"], 3);
    assert_eq!(summary["finality"]["stake_threshold_checked"], true);
}

#[test]
fn rejects_finality_hash_mismatch() {
    let proof = sample_world_finality_proof();
    let proof_path = std::env::temp_dir().join(format!(
        "oasis7-finality-proof-{}-hash-mismatch.cbor",
        std::process::id()
    ));
    fs::write(
        &proof_path,
        serde_cbor::to_vec(&proof).expect("encode finality proof cbor"),
    )
    .expect("write proof");
    let err = verify(Args {
        proof_path: PathBuf::new(),
        finality_proof_path: Some(proof_path.clone()),
        format: InputFormat::Cbor,
        expect_hash: Some("wrong-hash".to_string()),
        ..base_args()
    })
    .expect_err("hash mismatch");
    let _ = fs::remove_file(&proof_path);
    assert!(err.contains("finality proof hash mismatch"), "{err}");
}

#[test]
fn rejects_finality_commitment_tamper() {
    let mut proof = sample_world_finality_proof();
    proof.finality_commitments[0].votes.pop();
    let proof_path = std::env::temp_dir().join(format!(
        "oasis7-finality-proof-{}-below-threshold.json",
        std::process::id()
    ));
    write_json(&proof_path, &proof);
    let err = verify(Args {
        proof_path: PathBuf::new(),
        finality_proof_path: Some(proof_path.clone()),
        format: InputFormat::Json,
        ..base_args()
    })
    .expect_err("below threshold rejected");
    let _ = fs::remove_file(&proof_path);
    assert!(err.contains("signed stake below threshold"), "{err}");
}

#[test]
fn verifies_contiguous_world_head_proof_window() {
    let proofs = sample_proof_window();
    let window_path = write_window_fixture("valid", proofs.as_slice(), proofs.last());
    let summary = verify(Args {
        proof_path: PathBuf::new(),
        proof_window_path: Some(window_path.clone()),
        expect_world_id: Some("world-a".to_string()),
        expect_from_height: Some(40),
        expect_to_height: Some(42),
        expect_anchor_hash: Some("prev-block-39".to_string()),
        ..base_args()
    })
    .expect("verify proof window");
    let _ = fs::remove_dir_all(window_path.parent().expect("window parent"));
    assert_eq!(summary["status"], "pass");
    assert_eq!(summary["verifier_mode"], "proof_window_continuity");
    assert_eq!(summary["from_height"], 40);
    assert_eq!(summary["to_height"], 42);
    assert_eq!(summary["proof_count"], 3);
    assert_eq!(summary["trusted_anchor"]["height"], 39);
    assert_eq!(
        summary["claim_boundary"],
        "proof_window_continuity_evidence_only_not_full_light_client_or_mainnet_readiness"
    );
}

#[test]
fn rejects_proof_window_height_gap() {
    let first = sample_world_head_proof_at(40, "prev-block-39");
    let second = sample_world_head_proof_at(42, first.head.block_hash.as_str());
    let window_path = write_window_fixture("height-gap", &[first, second], None);
    let err = verify(Args {
        proof_path: PathBuf::new(),
        proof_window_path: Some(window_path.clone()),
        ..base_args()
    })
    .expect_err("height gap rejected");
    let _ = fs::remove_dir_all(window_path.parent().expect("window parent"));
    assert!(err.contains("proof window height gap"), "{err}");
}

#[test]
fn rejects_proof_window_prev_hash_fork() {
    let first = sample_world_head_proof_at(40, "prev-block-39");
    let second = sample_world_head_proof_at(41, "forked-prev-hash");
    let window_path = write_window_fixture("fork", &[first, second], None);
    let err = verify(Args {
        proof_path: PathBuf::new(),
        proof_window_path: Some(window_path.clone()),
        ..base_args()
    })
    .expect_err("prev hash fork rejected");
    let _ = fs::remove_dir_all(window_path.parent().expect("window parent"));
    assert!(err.contains("prev_block_hash mismatch"), "{err}");
}

#[test]
fn rejects_proof_window_below_quorum() {
    let first = sample_world_head_proof_at(40, "prev-block-39");
    let mut second = sample_world_head_proof_at(41, first.head.block_hash.as_str());
    second.consensus.vote_count = 1;
    let window_path = write_window_fixture("below-quorum", &[first, second], None);
    let err = verify(Args {
        proof_path: PathBuf::new(),
        proof_window_path: Some(window_path.clone()),
        ..base_args()
    })
    .expect_err("quorum violation rejected");
    let _ = fs::remove_dir_all(window_path.parent().expect("window parent"));
    assert!(err.contains("vote_count below quorum_threshold"), "{err}");
}

#[test]
fn rejects_proof_window_world_id_mismatch() {
    let first = sample_world_head_proof_at(40, "prev-block-39");
    let mut second = sample_world_head_proof_at(41, first.head.block_hash.as_str());
    second.world_id = "world-b".to_string();
    second.head.world_id = "world-b".to_string();
    second.block.world_id = "world-b".to_string();
    refresh_proof_block_hash(&mut second);
    let window_path = write_window_fixture("world-id-mismatch", &[first, second], None);
    let err = verify(Args {
        proof_window_path: Some(window_path.clone()),
        ..base_args()
    })
    .expect_err("world id mismatch rejected");
    let _ = fs::remove_dir_all(window_path.parent().expect("window parent"));
    assert!(err.contains("proof window world_id mismatch"), "{err}");
}

#[test]
fn rejects_proof_window_observed_head_mismatch() {
    let proofs = sample_proof_window();
    let mut observed = proofs.last().expect("last proof").clone();
    observed.head.block_hash = "wrong-observed-head".to_string();
    let window_path = write_window_fixture("observed-head-mismatch", &proofs, Some(&observed));
    let err = verify(Args {
        proof_window_path: Some(window_path.clone()),
        ..base_args()
    })
    .expect_err("observed head mismatch rejected");
    let _ = fs::remove_dir_all(window_path.parent().expect("window parent"));
    assert!(err.contains("observed head hash mismatch"), "{err}");
}

#[test]
fn rejects_proof_window_timestamp_rollback() {
    let first = sample_world_head_proof_at(40, "prev-block-39");
    let mut second = sample_world_head_proof_at(41, first.head.block_hash.as_str());
    second.timestamp_ms = first.timestamp_ms - 1;
    second.head.timestamp_ms = first.head.timestamp_ms - 1;
    second.block.timestamp_ms = first.block.timestamp_ms - 1;
    refresh_proof_block_hash(&mut second);
    let window_path = write_window_fixture("timestamp-rollback", &[first, second], None);
    let err = verify(Args {
        proof_window_path: Some(window_path.clone()),
        ..base_args()
    })
    .expect_err("timestamp rollback rejected");
    let _ = fs::remove_dir_all(window_path.parent().expect("window parent"));
    assert!(err.contains("timestamp regressed"), "{err}");
}

#[test]
fn rejects_proof_window_empty_proof_ref() {
    let proofs = sample_proof_window();
    let window_path = write_window_fixture("empty-proof-ref", &proofs, None);
    let mut manifest = read_json(&window_path);
    manifest["proofs"][1]["proof_ref"] = json!("");
    rewrite_json(&window_path, &manifest);
    let err = verify(Args {
        proof_window_path: Some(window_path.clone()),
        ..base_args()
    })
    .expect_err("empty proof ref rejected");
    let _ = fs::remove_dir_all(window_path.parent().expect("window parent"));
    assert!(err.contains("proof_ref missing"), "{err}");
}

#[test]
fn rejects_proof_window_entry_hash_mismatch() {
    let proofs = sample_proof_window();
    let window_path = write_window_fixture("entry-hash-mismatch", &proofs, None);
    let mut manifest = read_json(&window_path);
    manifest["proofs"][1]["expect_hash"] = json!("wrong-hash");
    rewrite_json(&window_path, &manifest);
    let err = verify(Args {
        proof_window_path: Some(window_path.clone()),
        ..base_args()
    })
    .expect_err("entry hash mismatch rejected");
    let _ = fs::remove_dir_all(window_path.parent().expect("window parent"));
    assert!(err.contains("hash mismatch"), "{err}");
}

#[test]
fn rejects_proof_window_anchor_mismatch() {
    let proofs = sample_proof_window();
    let window_path = write_window_fixture("anchor-mismatch", &proofs, None);
    let mut manifest = read_json(&window_path);
    manifest["trusted_anchor"]["block_hash"] = json!("wrong-anchor");
    rewrite_json(&window_path, &manifest);
    let err = verify(Args {
        proof_window_path: Some(window_path.clone()),
        ..base_args()
    })
    .expect_err("anchor mismatch rejected");
    let _ = fs::remove_dir_all(window_path.parent().expect("window parent"));
    assert!(err.contains("anchor hash mismatch"), "{err}");
}

#[test]
fn rejects_proof_window_missing_expected_anchor() {
    let proofs = sample_proof_window();
    let window_path = write_window_fixture("missing-expected-anchor", &proofs, None);
    let mut manifest = read_json(&window_path);
    manifest
        .as_object_mut()
        .expect("window manifest object")
        .remove("trusted_anchor");
    rewrite_json(&window_path, &manifest);
    let err = verify(Args {
        proof_window_path: Some(window_path.clone()),
        expect_anchor_hash: Some("prev-block-39".to_string()),
        ..base_args()
    })
    .expect_err("missing expected anchor rejected");
    let _ = fs::remove_dir_all(window_path.parent().expect("window parent"));
    assert!(err.contains("trusted_anchor missing"), "{err}");
}

#[test]
fn rejects_proof_window_quorum_zero() {
    let first = sample_world_head_proof_at(40, "prev-block-39");
    let mut second = sample_world_head_proof_at(41, first.head.block_hash.as_str());
    second.consensus.quorum_threshold = 0;
    let window_path = write_window_fixture("quorum-zero", &[first, second], None);
    let err = verify(Args {
        proof_window_path: Some(window_path.clone()),
        ..base_args()
    })
    .expect_err("zero quorum rejected");
    let _ = fs::remove_dir_all(window_path.parent().expect("window parent"));
    assert!(err.contains("quorum_threshold must be positive"), "{err}");
}

#[test]
fn rejects_proof_window_validator_count_below_threshold() {
    let first = sample_world_head_proof_at(40, "prev-block-39");
    let mut second = sample_world_head_proof_at(41, first.head.block_hash.as_str());
    second.consensus.validator_count = 1;
    let window_path = write_window_fixture("validator-count-low", &[first, second], None);
    let err = verify(Args {
        proof_window_path: Some(window_path.clone()),
        ..base_args()
    })
    .expect_err("validator count rejected");
    let _ = fs::remove_dir_all(window_path.parent().expect("window parent"));
    assert!(
        err.contains("validator_count below quorum_threshold"),
        "{err}"
    );
}

#[test]
fn rejects_proof_window_vote_count_above_validator_count() {
    let first = sample_world_head_proof_at(40, "prev-block-39");
    let mut second = sample_world_head_proof_at(41, first.head.block_hash.as_str());
    second.consensus.vote_count = 4;
    let window_path = write_window_fixture("vote-count-high", &[first, second], None);
    let err = verify(Args {
        proof_window_path: Some(window_path.clone()),
        ..base_args()
    })
    .expect_err("vote count rejected");
    let _ = fs::remove_dir_all(window_path.parent().expect("window parent"));
    assert!(err.contains("vote_count exceeds validator_count"), "{err}");
}

#[test]
fn rejects_proof_window_duplicate_approvers_below_threshold() {
    let first = sample_world_head_proof_at(40, "prev-block-39");
    let mut second = sample_world_head_proof_at(41, first.head.block_hash.as_str());
    second.consensus.approver_ids = vec!["validator-a".to_string(), "validator-a".to_string()];
    let window_path = write_window_fixture("duplicate-approvers", &[first, second], None);
    let err = verify(Args {
        proof_window_path: Some(window_path.clone()),
        ..base_args()
    })
    .expect_err("duplicate approvers rejected");
    let _ = fs::remove_dir_all(window_path.parent().expect("window parent"));
    assert!(err.contains("duplicate approvers"), "{err}");
}

#[test]
fn rejects_proof_window_duplicate_approvers_even_above_threshold() {
    let first = sample_world_head_proof_at(40, "prev-block-39");
    let mut second = sample_world_head_proof_at(41, first.head.block_hash.as_str());
    second.consensus.vote_count = 3;
    second.consensus.approver_ids = vec![
        "validator-a".to_string(),
        "validator-a".to_string(),
        "validator-b".to_string(),
    ];
    let window_path = write_window_fixture(
        "duplicate-approvers-above-threshold",
        &[first, second],
        None,
    );
    let err = verify(Args {
        proof_window_path: Some(window_path.clone()),
        ..base_args()
    })
    .expect_err("duplicate approvers rejected");
    let _ = fs::remove_dir_all(window_path.parent().expect("window parent"));
    assert!(err.contains("duplicate approvers"), "{err}");
}

#[test]
fn rejects_proof_window_unique_approvers_below_threshold() {
    let first = sample_world_head_proof_at(40, "prev-block-39");
    let mut second = sample_world_head_proof_at(41, first.head.block_hash.as_str());
    second.consensus.approver_ids = vec!["validator-a".to_string()];
    let window_path = write_window_fixture("unique-approvers-low", &[first, second], None);
    let err = verify(Args {
        proof_window_path: Some(window_path.clone()),
        ..base_args()
    })
    .expect_err("unique approvers rejected");
    let _ = fs::remove_dir_all(window_path.parent().expect("window parent"));
    assert!(
        err.contains("unique approvers below quorum_threshold"),
        "{err}"
    );
}

#[test]
fn rejects_proof_window_unsupported_entry_format() {
    let proofs = sample_proof_window();
    let window_path = write_window_fixture("unsupported-entry-format", &proofs, None);
    let mut manifest = read_json(&window_path);
    manifest["proofs"][0]["format"] = json!("yaml");
    rewrite_json(&window_path, &manifest);
    let err = verify(Args {
        proof_window_path: Some(window_path.clone()),
        ..base_args()
    })
    .expect_err("unsupported format rejected");
    let _ = fs::remove_dir_all(window_path.parent().expect("window parent"));
    assert!(
        err.contains("unsupported proof window entry format"),
        "{err}"
    );
}

#[test]
fn rejects_combined_proof_and_proof_window_args() {
    let err = parse_args([
        "verify".to_string(),
        "--proof".to_string(),
        "proof.cbor".to_string(),
        "--finality-proof".to_string(),
        "finality.json".to_string(),
    ])
    .expect_err("combined proof modes rejected");
    assert!(
            err.contains(
                "--proof, --proof-window, --state-receipt-proof, and --finality-proof cannot be combined"
            ),
            "{err}"
        );
}

#[test]
fn rejects_missing_proof_mode_args() {
    let err = parse_args(["verify".to_string()]).expect_err("missing proof mode rejected");
    assert!(
        err.contains(
            "--proof, --proof-window, --state-receipt-proof, or --finality-proof is required"
        ),
        "{err}"
    );
}

#[test]
fn sample_proof_writers_replace_atomically_and_clean_up_temp_files_on_failure() {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("time")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("oasis7-head-proof-atomic-{unique}"));
    let head_out = dir.join("head.json");
    fs::create_dir_all(&dir).expect("create dir");
    fs::write(&head_out, b"stale").expect("seed stale bytes");
    write_sample_head_json(&head_out).expect("atomic replace head sample");
    let decoded: WorldHeadProofV1 =
        serde_json::from_slice(&fs::read(&head_out).expect("read head")).expect("valid head json");
    assert_eq!(decoded.height, 42);

    let colliding_dir = dir.join("colliding_finality.json");
    fs::create_dir_all(&colliding_dir).expect("create colliding dir");
    assert!(write_sample_finality_json(&colliding_dir).is_err());
    assert!(write_sample_state_receipt_json(&colliding_dir).is_err());

    let leaked = fs::read_dir(&dir)
        .expect("read dir")
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().contains(".tmp."))
        .count();
    assert_eq!(leaked, 0);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn verify_proof_window_rejects_u64_max_anchor_and_from_height_overflow() {
    let first = sample_world_head_proof_at(1, "prev-block-0");
    let second = sample_world_head_proof_at(2, first.head.block_hash.as_str());
    let window_path = write_window_fixture("height-overflow-bounds", &[first, second], None);

    let mut anchor_overflow = read_json(&window_path);
    anchor_overflow["trusted_anchor"]["height"] = json!(u64::MAX);
    rewrite_json(&window_path, &anchor_overflow);
    let err = verify(Args {
        proof_window_path: Some(window_path.clone()),
        ..base_args()
    })
    .expect_err("u64::MAX anchor height must fail checked_add(1)");
    assert!(err.contains("anchor height overflow"), "{err}");

    let mut from_overflow = read_json(&window_path);
    from_overflow["from_height"] = json!(u64::MAX);
    from_overflow["to_height"] = json!(u64::MAX);
    let mut max_proof = sample_world_head_proof_at(u64::MAX, "prev-block-max");
    refresh_proof_block_hash(&mut max_proof);
    let proof0_path = window_path
        .parent()
        .expect("window parent")
        .join("proof-0.json");
    write_json(&proof0_path, &max_proof);
    from_overflow["proofs"][0]["expect_hash"] = json!(max_proof.proof_hash().expect("hash"));
    from_overflow["trusted_anchor"]["height"] = json!(u64::MAX - 1);
    from_overflow["trusted_anchor"]["block_hash"] = json!(max_proof.block.prev_block_hash);
    rewrite_json(&window_path, &from_overflow);
    let err = verify(Args {
        proof_window_path: Some(window_path.clone()),
        ..base_args()
    })
    .expect_err("from_height=u64::MAX with 2 proofs must fail checked_add(index)");
    let _ = fs::remove_dir_all(window_path.parent().expect("window parent"));
    assert!(err.contains("proof window height overflow"), "{err}");
}
