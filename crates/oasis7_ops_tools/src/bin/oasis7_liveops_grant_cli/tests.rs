use super::*;
use oasis7_runtime::{
    GovernanceMainTokenControllerRegistry, GovernanceThresholdSignerPolicy,
    MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL,
    MAIN_TOKEN_TREASURY_BUCKET_RESTRICTED_STARTER_CLAIM_LIVEOPS_POOL, MainTokenSupplyState,
};
use std::collections::{BTreeMap, BTreeSet};
fn temp_dir(prefix: &str) -> PathBuf {
    oasis7_ops_tools::unique_temp_dir("liveops-grant-cli", prefix, true)
}

fn sample_policy(public_key_hex: &str) -> GovernanceThresholdSignerPolicy {
    GovernanceThresholdSignerPolicy {
        threshold: 1,
        allowed_public_keys: BTreeSet::from([public_key_hex.to_string()]),
    }
}

fn sample_registry() -> GovernanceMainTokenControllerRegistry {
    GovernanceMainTokenControllerRegistry {
        genesis_controller_account_id: "msig.genesis.v1".to_string(),
        treasury_bucket_controller_slots: BTreeMap::from([(
            MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL.to_string(),
            "msig.ecosystem_governance.v1".to_string(),
        )]),
        restricted_starter_claim_admin_account_ids: BTreeSet::from([DEFAULT_ISSUER_ID.to_string()]),
        controller_signer_policies: BTreeMap::from([
            (
                "msig.genesis.v1".to_string(),
                sample_policy("6249e5a58278dbc4e629a16b5d33f6b84c39e3ceeb10e963bb9ef64ea4daac30"),
            ),
            (
                "msig.ecosystem_governance.v1".to_string(),
                sample_policy("13c160fc0f516b9a5663aa00c2a5446be6467f68ce341fdd79cdb64224dffd20"),
            ),
            (
                DEFAULT_ISSUER_ID.to_string(),
                sample_policy("10fa4d90abf753ec1aa54aee3ea53bab25f43e7078897e1fb6a3777af2255bcb"),
            ),
        ]),
    }
}

fn sample_world_dir() -> PathBuf {
    let world_dir = temp_dir("world");
    let mut world = oasis7_runtime_world_host::world::new();
    world.set_main_token_supply(MainTokenSupplyState {
        total_supply: 10_000,
        circulating_supply: 0,
        total_issued: 10_000,
        total_burned: 0,
    });
    world
        .set_governance_main_token_controller_registry(sample_registry())
        .expect("set controller registry");
    world
        .set_main_token_treasury_balance(MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL, 1_000)
        .expect("set ecosystem treasury");
    world
        .set_main_token_treasury_balance(
            MAIN_TOKEN_TREASURY_BUCKET_RESTRICTED_STARTER_CLAIM_LIVEOPS_POOL,
            600,
        )
        .expect("set restricted liveops treasury");
    world.save_to_dir(world_dir.as_path()).expect("save world");
    world_dir
}

#[test]
fn parse_issue_command_defaults_issuer_to_liveops() {
    let command = parse_command(
        [
            "issue",
            "--world-dir",
            "/tmp/world",
            "--beneficiary-account-id",
            "oc:pk:test",
            "--amount",
            "300",
            "--issuance-reason",
            "preview_allowlist",
            "--expires-at-epoch",
            "5",
        ]
        .into_iter(),
    )
    .expect("parse command");
    let CliCommand::Issue(command) = command else {
        panic!("expected issue command");
    };
    assert_eq!(command.issuer_account_id, DEFAULT_ISSUER_ID);
}

#[test]
fn issue_command_applies_and_persists_restricted_grant() {
    let world_dir = sample_world_dir();
    let command = IssueCommand {
        world_dir: world_dir.clone(),
        issuer_account_id: DEFAULT_ISSUER_ID.to_string(),
        beneficiary_account_id: "oc:pk:beneficiary".to_string(),
        amount: 300,
        issuance_reason: "preview_allowlist".to_string(),
        expires_at_epoch: 5,
        dry_run: false,
        json: false,
    };

    let report = execute_issue(&command).expect("issue should succeed");
    assert!(report.rejection.is_none(), "{report:?}");
    assert!(report.persisted);
    assert_eq!(report.beneficiary_restricted_balance_after, 300);
    assert_eq!(report.restricted_claim_liveops_treasury_balance_after, 300);
    assert!(
        report
            .action_events
            .iter()
            .any(|event| event.kind == "restricted_grant_issued")
    );

    let restored =
        oasis7_runtime_world_host::world::load_from_dir(world_dir.as_path()).expect("reload world");
    let grant = restored
        .restricted_starter_claim_grant("oc:pk:beneficiary")
        .expect("grant exists");
    assert_eq!(grant.issued_amount, 300);
    assert_eq!(grant.status, RestrictedStarterClaimGrantStatus::Issued);
}

#[test]
fn revoke_command_revokes_existing_grant() {
    let world_dir = sample_world_dir();
    execute_issue(&IssueCommand {
        world_dir: world_dir.clone(),
        issuer_account_id: DEFAULT_ISSUER_ID.to_string(),
        beneficiary_account_id: "oc:pk:beneficiary".to_string(),
        amount: 300,
        issuance_reason: "qa_seed".to_string(),
        expires_at_epoch: 6,
        dry_run: false,
        json: false,
    })
    .expect("seed grant");

    let report = execute_revoke(&RevokeCommand {
        world_dir: world_dir.clone(),
        issuer_account_id: DEFAULT_ISSUER_ID.to_string(),
        beneficiary_account_id: "oc:pk:beneficiary".to_string(),
        revoke_reason: "qa_window_closed".to_string(),
        dry_run: false,
        json: false,
    })
    .expect("revoke should succeed");
    assert!(report.rejection.is_none(), "{report:?}");
    assert!(report.persisted);
    assert_eq!(report.restricted_claim_liveops_treasury_balance_after, 600);
    assert!(
        report
            .action_events
            .iter()
            .any(|event| event.kind == "restricted_grant_revoked")
    );

    let restored =
        oasis7_runtime_world_host::world::load_from_dir(world_dir.as_path()).expect("reload world");
    let grant = restored
        .restricted_starter_claim_grant("oc:pk:beneficiary")
        .expect("grant exists");
    assert_eq!(grant.status, RestrictedStarterClaimGrantStatus::Revoked);
    assert_eq!(grant.status_reason.as_deref(), Some("qa_window_closed"));
}

#[test]
fn status_command_reports_admin_and_beneficiary_state() {
    let world_dir = sample_world_dir();
    execute_issue(&IssueCommand {
        world_dir: world_dir.clone(),
        issuer_account_id: DEFAULT_ISSUER_ID.to_string(),
        beneficiary_account_id: "oc:pk:beneficiary".to_string(),
        amount: 300,
        issuance_reason: "liveops_campaign".to_string(),
        expires_at_epoch: 7,
        dry_run: false,
        json: false,
    })
    .expect("seed grant");

    let report = execute_status(&StatusCommand {
        world_dir,
        issuer_account_id: DEFAULT_ISSUER_ID.to_string(),
        beneficiary_account_id: Some("oc:pk:beneficiary".to_string()),
        json: false,
    })
    .expect("status");
    assert!(report.admin_registry_configured);
    assert!(report.issuer_is_allowlisted_admin);
    assert!(report.issuer_has_signer_policy);
    assert_eq!(report.restricted_claim_liveops_treasury_balance, 300);
    assert_eq!(
        report.beneficiary_restricted_balance,
        Some(300),
        "{report:?}"
    );
    assert_eq!(
        report
            .beneficiary_grant
            .as_ref()
            .map(|grant| grant.status.as_str()),
        Some("issued")
    );
}
