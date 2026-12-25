//! Real signed ordinary page and retained permission chain loader regressions.
use super::*;
use crate::formal_live_recovery_test_support::{
    normal_execution_proof, permission_evidence_at_cut,
};
use oasis7_distfs::controlled_authority::formal::*;
use oasis7_world_service::formal_read::{
    FormalReadHistoryPageV1, FormalReadHistoryV1, FormalReadReplayCursorV1, FormalReadStepV1,
};

fn cursor(a: &VerifiedFormalReadAnchorV1) -> FormalReadReplayCursorV1 {
    FormalReadReplayCursorV1 {
        schema_version: 1,
        anchor: oasis7_client_api::world_service::FormalReadAnchorRefV1 {
            position: a.head().record().position,
            record_id: a.head().head().record_id,
            active_authority_id: a.authority().authority_id().unwrap(),
        },
        checkpoint_digest: a.checkpoint().digest().unwrap(),
        last_recovery_digest: None,
        pending_recovery_digest: None,
        requires_v2_checkpoint: false,
    }
}
fn page(
    origin: &VerifiedFormalReadAnchorV1,
    salt: u8,
) -> (FormalReadHistoryPageV1, VerifiedFormalReadAnchorV1) {
    let proof = normal_execution_proof(origin.authority(), origin.head(), salt, [4, 5, 6]);
    let commit =
        verify_formal_qualified(&proof, origin.authority(), Some(origin.head()), None).unwrap();
    let cut = origin
        .after_verified_commit(origin.authority().clone(), commit)
        .unwrap();
    (
        FormalReadHistoryPageV1 {
            schema_version: 1,
            start: cursor(origin),
            history: FormalReadHistoryV1 {
                schema_version: 1,
                steps: vec![FormalReadStepV1::Commit(Box::new(proof))],
            },
            end: cursor(&cut),
        },
        cut,
    )
}
#[test]
fn formal_recovery_loader_advanced_cut_and_retained_chain_preserve_c0_and_reject_forks() {
    let fixture = Fixture::new();
    let c0 = fixture.anchor.clone();
    let trust_bytes = fs::read(fixture.root.0.join("formal-read-trust.json")).unwrap();
    let trust: FormalReadTrustConfigV1 = serde_json::from_slice(&trust_bytes).unwrap();
    let (first_page, cut) = page(&c0, 71);
    let initial_floor = issuer::IssuerAnchorV1::initial(c0.authority().policy()).unwrap();
    let (raw2, verified2) = permission_evidence_at_cut(
        &cut,
        &trust.initial_trust,
        2,
        [10, 11, 12],
        [5, 6],
        None,
        &initial_floor,
    );
    let active2 = cut.with_empty_recovery(verified2.recovery()).unwrap();
    let (raw3, verified3) = permission_evidence_at_cut(
        &active2,
        &trust.initial_trust,
        3,
        [13, 14, 15],
        [11, 12],
        Some(&verified2),
        &raw2.issuer_witness.body.current_anchor,
    );
    let directory = fixture.root.0.join("origin-pages");
    fs::create_dir(&directory).unwrap();
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
    let page_path = directory.join("00000000000000000000.cbor");
    write_private(&page_path, &first_page.encode_bytes().unwrap());
    let permission_path = fixture.root.0.join("permission.json");
    write_private(&permission_path, &serde_json::to_vec(&raw3).unwrap());
    let floor_path = fixture.root.0.join("issuer-minimum.json");
    let floor = recovery_config::FormalRecoveryIssuerMinimumFileV1 {
        schema_version: 1,
        world: c0.authority().definition().world.clone(),
        full_policy_digest: c0.authority().policy().digest().unwrap(),
        recovery_issuer_public_key: c0.authority().policy().recovery_issuer_public_key.clone(),
        issuer_anchor_public_key: c0.authority().policy().issuer_anchor_public_key.clone(),
        anchor: initial_floor.clone(),
    };
    write_private(&floor_path, &serde_json::to_vec(&floor).unwrap());
    let load = || {
        recovery_config::load_recovery_permission(
            &permission_path,
            &floor_path,
            Some(&directory),
            &trust,
            &c0,
        )
    };
    let actual = load().unwrap();
    assert_eq!(
        actual.external_anchor().checkpoint(),
        verified3.external_anchor().checkpoint()
    );
    assert_eq!(actual.cut().head(), cut.head().head());
    assert_recovery_lineage_config_err(
        &recovery_config::load_recovery_permission(
            &permission_path,
            &floor_path,
            None,
            &trust,
            &c0,
        ),
        "recovery_config::load_recovery_permission(&permission_path, &floor_pa...",
    );
    let (fork_page, fork_cut) = page(&c0, 81);
    write_private(&page_path, &fork_page.encode_bytes().unwrap());
    assert_recovery_lineage_config_err(&load(), "load()");
    write_private(&page_path, &first_page.encode_bytes().unwrap());
    let (fork2, _) = permission_evidence_at_cut(
        &fork_cut,
        &trust.initial_trust,
        2,
        [10, 11, 12],
        [5, 6],
        None,
        &initial_floor,
    );
    let mut bad = raw3.clone();
    bad.prior_permission = Some(Box::new(fork2));
    write_private(&permission_path, &serde_json::to_vec(&bad).unwrap());
    assert_recovery_lineage_config_err(&load(), "load()");
    let mut bad = raw3;
    bad.predecessor_checkpoint.head_record.request_digest = fixtures::h(222);
    write_private(&permission_path, &serde_json::to_vec(&bad).unwrap());
    assert_recovery_lineage_config_err(&load(), "load()");
    assert_eq!(
        fs::read(fixture.root.0.join("formal-read-trust.json")).unwrap(),
        trust_bytes
    );
    assert_eq!(
        fs::read_dir(fixture.root.0.join("writer")).unwrap().count(),
        0
    );
}

fn assert_recovery_lineage_config_err<T, E: std::fmt::Debug>(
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
