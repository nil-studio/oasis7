use oasis7_client_api::{MainTokenWireAmount, decimal_u128_wire};
use oasis7_runtime::{
    Action, CausedBy, DomainEvent, MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL,
    MAIN_TOKEN_TREASURY_BUCKET_RESTRICTED_STARTER_CLAIM_LIVEOPS_POOL, RejectReason,
    RestrictedStarterClaimGrantState, RestrictedStarterClaimGrantStatus, World, WorldEvent,
    WorldEventBody,
};
use serde::Serialize;
use std::env;
use std::path::{Path, PathBuf};
use std::process;

const DEFAULT_ISSUER_ID: &str = "liveops";

#[derive(Debug, Clone, PartialEq, Eq)]
enum CliCommand {
    Issue(IssueCommand),
    Revoke(RevokeCommand),
    Status(StatusCommand),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct IssueCommand {
    world_dir: PathBuf,
    issuer_account_id: String,
    beneficiary_account_id: String,
    amount: MainTokenWireAmount,
    issuance_reason: String,
    expires_at_epoch: u64,
    dry_run: bool,
    json: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RevokeCommand {
    world_dir: PathBuf,
    issuer_account_id: String,
    beneficiary_account_id: String,
    revoke_reason: String,
    dry_run: bool,
    json: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct StatusCommand {
    world_dir: PathBuf,
    issuer_account_id: String,
    beneficiary_account_id: Option<String>,
    json: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct ActionEventSummary {
    kind: String,
    detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct GrantSnapshot {
    beneficiary_account_id: String,
    issuer_id: String,
    issuance_reason: String,
    source_treasury_bucket_id: String,
    spend_scope: String,
    #[serde(with = "decimal_u128_wire")]
    issued_amount: u128,
    issued_at_epoch: u64,
    expires_at_epoch: u64,
    status: String,
    status_updated_at_epoch: Option<u64>,
    status_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct StatusReport {
    world_dir: String,
    current_tick: u64,
    #[serde(with = "decimal_u128_wire")]
    ecosystem_treasury_balance: u128,
    #[serde(with = "decimal_u128_wire")]
    restricted_claim_liveops_treasury_balance: u128,
    admin_registry_configured: bool,
    admin_account_ids: Vec<String>,
    issuer_account_id: String,
    issuer_is_allowlisted_admin: bool,
    issuer_has_signer_policy: bool,
    beneficiary_account_id: Option<String>,
    #[serde(with = "decimal_u128_wire::option")]
    beneficiary_restricted_balance: Option<u128>,
    beneficiary_grant: Option<GrantSnapshot>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct IssueReport {
    world_dir: String,
    action_id: u64,
    dry_run: bool,
    persisted: bool,
    issuer_account_id: String,
    beneficiary_account_id: String,
    #[serde(with = "decimal_u128_wire")]
    amount: u128,
    issuance_reason: String,
    expires_at_epoch: u64,
    #[serde(with = "decimal_u128_wire")]
    ecosystem_treasury_balance_after: u128,
    #[serde(with = "decimal_u128_wire")]
    restricted_claim_liveops_treasury_balance_after: u128,
    #[serde(with = "decimal_u128_wire")]
    beneficiary_restricted_balance_after: u128,
    beneficiary_grant: Option<GrantSnapshot>,
    action_events: Vec<ActionEventSummary>,
    rejection: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct RevokeReport {
    world_dir: String,
    action_id: u64,
    dry_run: bool,
    persisted: bool,
    issuer_account_id: String,
    beneficiary_account_id: String,
    revoke_reason: String,
    #[serde(with = "decimal_u128_wire")]
    ecosystem_treasury_balance_after: u128,
    #[serde(with = "decimal_u128_wire")]
    restricted_claim_liveops_treasury_balance_after: u128,
    #[serde(with = "decimal_u128_wire")]
    beneficiary_restricted_balance_after: u128,
    beneficiary_grant: Option<GrantSnapshot>,
    action_events: Vec<ActionEventSummary>,
    rejection: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum CommandReport {
    Issue(IssueReport),
    Revoke(RevokeReport),
    Status(StatusReport),
}

impl CommandReport {
    fn is_success(&self) -> bool {
        match self {
            Self::Issue(report) => report.rejection.is_none(),
            Self::Revoke(report) => report.rejection.is_none(),
            Self::Status(_) => true,
        }
    }

    fn render_human(&self) -> String {
        match self {
            Self::Issue(report) => render_issue_report(report),
            Self::Revoke(report) => render_revoke_report(report),
            Self::Status(report) => render_status_report(report),
        }
    }
}

fn main() {
    let raw_args: Vec<String> = env::args().skip(1).collect();
    if raw_args.is_empty() || raw_args.iter().any(|arg| arg == "--help" || arg == "-h") {
        print_help();
        return;
    }

    let command = match parse_command(raw_args.iter().map(String::as_str)) {
        Ok(command) => command,
        Err(err) => {
            eprintln!("{err}");
            print_help();
            process::exit(1);
        }
    };
    let json = command_json(&command);
    let report = match run_command(&command) {
        Ok(report) => report,
        Err(err) => {
            eprintln!("oasis7_liveops_grant_cli failed: {err}");
            process::exit(1);
        }
    };
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report_to_json(&report)).expect("encode report")
        );
    } else {
        println!("{}", report.render_human());
    }
    if !report.is_success() {
        process::exit(2);
    }
}

fn parse_command<'a>(mut args: impl Iterator<Item = &'a str>) -> Result<CliCommand, String> {
    let Some(subcommand) = args.next() else {
        return Err("missing subcommand".to_string());
    };
    match subcommand {
        "issue" => parse_issue_command(args).map(CliCommand::Issue),
        "revoke" => parse_revoke_command(args).map(CliCommand::Revoke),
        "status" => parse_status_command(args).map(CliCommand::Status),
        other => Err(format!("unknown subcommand: {other}")),
    }
}

fn parse_issue_command<'a>(args: impl Iterator<Item = &'a str>) -> Result<IssueCommand, String> {
    let mut world_dir: Option<PathBuf> = None;
    let mut issuer_account_id = DEFAULT_ISSUER_ID.to_string();
    let mut beneficiary_account_id: Option<String> = None;
    let mut amount: Option<MainTokenWireAmount> = None;
    let mut issuance_reason: Option<String> = None;
    let mut expires_at_epoch: Option<u64> = None;
    let mut dry_run = false;
    let mut json = false;
    let mut iter = args.peekable();

    while let Some(arg) = iter.next() {
        match arg {
            "--world-dir" => {
                world_dir = Some(PathBuf::from(parse_required_value(
                    &mut iter,
                    "--world-dir",
                )?));
            }
            "--issuer-id" => {
                issuer_account_id = parse_required_value(&mut iter, "--issuer-id")?;
            }
            "--beneficiary-account-id" => {
                beneficiary_account_id =
                    Some(parse_required_value(&mut iter, "--beneficiary-account-id")?);
            }
            "--amount" => {
                amount = Some(parse_positive_wire_amount(&mut iter, "--amount")?);
            }
            "--issuance-reason" => {
                issuance_reason = Some(parse_required_value(&mut iter, "--issuance-reason")?);
            }
            "--expires-at-epoch" => {
                expires_at_epoch = Some(parse_positive_u64(&mut iter, "--expires-at-epoch")?);
            }
            "--dry-run" => dry_run = true,
            "--json" => json = true,
            other => return Err(format!("unknown issue option: {other}")),
        }
    }

    Ok(IssueCommand {
        world_dir: world_dir.ok_or_else(|| "--world-dir is required".to_string())?,
        issuer_account_id,
        beneficiary_account_id: beneficiary_account_id
            .ok_or_else(|| "--beneficiary-account-id is required".to_string())?,
        amount: amount.ok_or_else(|| "--amount is required".to_string())?,
        issuance_reason: issuance_reason
            .ok_or_else(|| "--issuance-reason is required".to_string())?,
        expires_at_epoch: expires_at_epoch
            .ok_or_else(|| "--expires-at-epoch is required".to_string())?,
        dry_run,
        json,
    })
}

fn parse_revoke_command<'a>(args: impl Iterator<Item = &'a str>) -> Result<RevokeCommand, String> {
    let mut world_dir: Option<PathBuf> = None;
    let mut issuer_account_id = DEFAULT_ISSUER_ID.to_string();
    let mut beneficiary_account_id: Option<String> = None;
    let mut revoke_reason: Option<String> = None;
    let mut dry_run = false;
    let mut json = false;
    let mut iter = args.peekable();

    while let Some(arg) = iter.next() {
        match arg {
            "--world-dir" => {
                world_dir = Some(PathBuf::from(parse_required_value(
                    &mut iter,
                    "--world-dir",
                )?));
            }
            "--issuer-id" => {
                issuer_account_id = parse_required_value(&mut iter, "--issuer-id")?;
            }
            "--beneficiary-account-id" => {
                beneficiary_account_id =
                    Some(parse_required_value(&mut iter, "--beneficiary-account-id")?);
            }
            "--revoke-reason" => {
                revoke_reason = Some(parse_required_value(&mut iter, "--revoke-reason")?);
            }
            "--dry-run" => dry_run = true,
            "--json" => json = true,
            other => return Err(format!("unknown revoke option: {other}")),
        }
    }

    Ok(RevokeCommand {
        world_dir: world_dir.ok_or_else(|| "--world-dir is required".to_string())?,
        issuer_account_id,
        beneficiary_account_id: beneficiary_account_id
            .ok_or_else(|| "--beneficiary-account-id is required".to_string())?,
        revoke_reason: revoke_reason.ok_or_else(|| "--revoke-reason is required".to_string())?,
        dry_run,
        json,
    })
}

fn parse_status_command<'a>(args: impl Iterator<Item = &'a str>) -> Result<StatusCommand, String> {
    let mut world_dir: Option<PathBuf> = None;
    let mut issuer_account_id = DEFAULT_ISSUER_ID.to_string();
    let mut beneficiary_account_id: Option<String> = None;
    let mut json = false;
    let mut iter = args.peekable();

    while let Some(arg) = iter.next() {
        match arg {
            "--world-dir" => {
                world_dir = Some(PathBuf::from(parse_required_value(
                    &mut iter,
                    "--world-dir",
                )?));
            }
            "--issuer-id" => {
                issuer_account_id = parse_required_value(&mut iter, "--issuer-id")?;
            }
            "--beneficiary-account-id" => {
                beneficiary_account_id =
                    Some(parse_required_value(&mut iter, "--beneficiary-account-id")?);
            }
            "--json" => json = true,
            other => return Err(format!("unknown status option: {other}")),
        }
    }

    Ok(StatusCommand {
        world_dir: world_dir.ok_or_else(|| "--world-dir is required".to_string())?,
        issuer_account_id,
        beneficiary_account_id,
        json,
    })
}

use oasis7_ops_tools::parse_required_cli_value as parse_required_value;

fn parse_positive_u64<'a>(
    iter: &mut std::iter::Peekable<impl Iterator<Item = &'a str>>,
    flag: &str,
) -> Result<u64, String> {
    let value = parse_required_value(iter, flag)?;
    value
        .parse::<u64>()
        .ok()
        .filter(|parsed| *parsed > 0)
        .ok_or_else(|| format!("{flag} requires a positive integer"))
}

fn into_u128<T: Into<u128>>(value: T) -> u128 {
    value.into()
}

fn parse_positive_wire_amount<'a>(
    iter: &mut std::iter::Peekable<impl Iterator<Item = &'a str>>,
    flag: &str,
) -> Result<MainTokenWireAmount, String> {
    let raw = parse_required_value(iter, flag)?;
    let trimmed = raw.trim();
    let atomic: u128 = if let Some(human) = trimmed
        .strip_suffix("OC")
        .or_else(|| trimmed.strip_suffix("oc"))
    {
        let human = human.trim();
        let (w, f) = human.split_once('.').unwrap_or((human, ""));
        if w.is_empty()
            || !w.bytes().all(|b| b.is_ascii_digit())
            || !f.bytes().all(|b| b.is_ascii_digit())
            || f.len() > 9
        {
            return Err(format!("{flag} requires a positive OC amount"));
        }
        let whole = w
            .parse::<u128>()
            .map_err(|_| format!("{flag} requires a positive OC amount"))?;
        let mut frac = 0_u128;
        for b in f.bytes() {
            frac = frac * 10 + u128::from(b - b'0');
        }
        whole
            .checked_mul(1_000_000_000)
            .and_then(|v| v.checked_add(frac * 10_u128.pow(9 - f.len() as u32)))
            .ok_or_else(|| format!("{flag} amount overflow"))?
    } else {
        trimmed
            .parse::<u128>()
            .map_err(|_| format!("{flag} requires a positive integer"))?
    };
    if atomic == 0 {
        return Err(format!("{flag} requires a positive integer"));
    }
    MainTokenWireAmount::try_from(atomic).map_err(|_| format!("{flag} exceeds current wire limit"))
}

fn command_json(command: &CliCommand) -> bool {
    match command {
        CliCommand::Issue(command) => command.json,
        CliCommand::Revoke(command) => command.json,
        CliCommand::Status(command) => command.json,
    }
}

fn run_command(command: &CliCommand) -> Result<CommandReport, String> {
    match command {
        CliCommand::Issue(command) => execute_issue(command).map(CommandReport::Issue),
        CliCommand::Revoke(command) => execute_revoke(command).map(CommandReport::Revoke),
        CliCommand::Status(command) => execute_status(command).map(CommandReport::Status),
    }
}

fn execute_issue(command: &IssueCommand) -> Result<IssueReport, String> {
    let mut world = load_existing_world(command.world_dir.as_path())?;
    let journal_len_before = world.journal().events.len();
    let action_id = world.submit_action(Action::IssueRestrictedStarterClaimGrant {
        issuer_account_id: command.issuer_account_id.clone(),
        beneficiary_account_id: command.beneficiary_account_id.clone(),
        amount: command.amount,
        issuance_reason: command.issuance_reason.clone(),
        expires_at_epoch: command.expires_at_epoch,
    });
    world
        .step()
        .map_err(|err| format!("execute issue restricted grant action failed: {err:?}"))?;
    let action_events = collect_action_events(&world, journal_len_before, action_id);
    let rejection = find_action_rejection(&action_events);
    let persisted = rejection.is_none() && !command.dry_run;
    if persisted {
        world
            .save_to_dir(command.world_dir.as_path())
            .map_err(|err| format!("save world {} failed: {err:?}", command.world_dir.display()))?;
    }
    Ok(IssueReport {
        world_dir: command.world_dir.display().to_string(),
        action_id,
        dry_run: command.dry_run,
        persisted,
        issuer_account_id: command.issuer_account_id.clone(),
        beneficiary_account_id: command.beneficiary_account_id.clone(),
        amount: into_u128(command.amount),
        issuance_reason: command.issuance_reason.clone(),
        expires_at_epoch: command.expires_at_epoch,
        ecosystem_treasury_balance_after: into_u128(
            world.main_token_treasury_balance(MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL),
        ),
        restricted_claim_liveops_treasury_balance_after: into_u128(
            world.main_token_treasury_balance(
                MAIN_TOKEN_TREASURY_BUCKET_RESTRICTED_STARTER_CLAIM_LIVEOPS_POOL,
            ),
        ),
        beneficiary_restricted_balance_after: into_u128(
            world.main_token_restricted_starter_claim_balance(
                command.beneficiary_account_id.as_str(),
            ),
        ),
        beneficiary_grant: world
            .restricted_starter_claim_grant(command.beneficiary_account_id.as_str())
            .map(grant_snapshot_from_state),
        action_events: summarize_action_events(&action_events),
        rejection,
    })
}

fn execute_revoke(command: &RevokeCommand) -> Result<RevokeReport, String> {
    let mut world = load_existing_world(command.world_dir.as_path())?;
    let journal_len_before = world.journal().events.len();
    let action_id = world.submit_action(Action::RevokeRestrictedStarterClaimGrant {
        issuer_account_id: command.issuer_account_id.clone(),
        beneficiary_account_id: command.beneficiary_account_id.clone(),
        revoke_reason: command.revoke_reason.clone(),
    });
    world
        .step()
        .map_err(|err| format!("execute revoke restricted grant action failed: {err:?}"))?;
    let action_events = collect_action_events(&world, journal_len_before, action_id);
    let rejection = find_action_rejection(&action_events);
    let persisted = rejection.is_none() && !command.dry_run;
    if persisted {
        world
            .save_to_dir(command.world_dir.as_path())
            .map_err(|err| format!("save world {} failed: {err:?}", command.world_dir.display()))?;
    }
    Ok(RevokeReport {
        world_dir: command.world_dir.display().to_string(),
        action_id,
        dry_run: command.dry_run,
        persisted,
        issuer_account_id: command.issuer_account_id.clone(),
        beneficiary_account_id: command.beneficiary_account_id.clone(),
        revoke_reason: command.revoke_reason.clone(),
        ecosystem_treasury_balance_after: into_u128(
            world.main_token_treasury_balance(MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL),
        ),
        restricted_claim_liveops_treasury_balance_after: into_u128(
            world.main_token_treasury_balance(
                MAIN_TOKEN_TREASURY_BUCKET_RESTRICTED_STARTER_CLAIM_LIVEOPS_POOL,
            ),
        ),
        beneficiary_restricted_balance_after: into_u128(
            world.main_token_restricted_starter_claim_balance(
                command.beneficiary_account_id.as_str(),
            ),
        ),
        beneficiary_grant: world
            .restricted_starter_claim_grant(command.beneficiary_account_id.as_str())
            .map(grant_snapshot_from_state),
        action_events: summarize_action_events(&action_events),
        rejection,
    })
}

fn execute_status(command: &StatusCommand) -> Result<StatusReport, String> {
    let world = load_existing_world(command.world_dir.as_path())?;
    let registry = world.governance_main_token_controller_registry();
    let admin_account_ids = registry
        .map(|registry| {
            registry
                .restricted_starter_claim_admin_account_ids
                .iter()
                .cloned()
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let issuer_is_allowlisted_admin = registry.is_some_and(|registry| {
        registry
            .restricted_starter_claim_admin_account_ids
            .contains(command.issuer_account_id.as_str())
    });
    let issuer_has_signer_policy = registry.is_some_and(|registry| {
        registry
            .controller_signer_policies
            .contains_key(command.issuer_account_id.as_str())
    });
    let beneficiary_restricted_balance =
        command.beneficiary_account_id.as_ref().map(|account_id| {
            into_u128(world.main_token_restricted_starter_claim_balance(account_id.as_str()))
        });
    let beneficiary_grant = command
        .beneficiary_account_id
        .as_ref()
        .and_then(|account_id| world.restricted_starter_claim_grant(account_id.as_str()))
        .map(grant_snapshot_from_state);
    Ok(StatusReport {
        world_dir: command.world_dir.display().to_string(),
        current_tick: world.state().time,
        ecosystem_treasury_balance: into_u128(
            world.main_token_treasury_balance(MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL),
        ),
        restricted_claim_liveops_treasury_balance: into_u128(world.main_token_treasury_balance(
            MAIN_TOKEN_TREASURY_BUCKET_RESTRICTED_STARTER_CLAIM_LIVEOPS_POOL,
        )),
        admin_registry_configured: registry.is_some(),
        admin_account_ids,
        issuer_account_id: command.issuer_account_id.clone(),
        issuer_is_allowlisted_admin,
        issuer_has_signer_policy,
        beneficiary_account_id: command.beneficiary_account_id.clone(),
        beneficiary_restricted_balance,
        beneficiary_grant,
    })
}

fn load_existing_world(world_dir: &Path) -> Result<World, String> {
    let snapshot_path = world_dir.join("snapshot.json");
    let journal_path = world_dir.join("journal.json");
    if !snapshot_path.exists() || !journal_path.exists() {
        return Err(format!(
            "world_dir {} is missing snapshot.json or journal.json",
            world_dir.display()
        ));
    }
    oasis7_runtime_world_host::world::load_from_dir(world_dir)
        .map_err(|err| format!("load world {} failed: {err:?}", world_dir.display()))
}

fn collect_action_events(world: &World, start_idx: usize, action_id: u64) -> Vec<WorldEvent> {
    world
        .journal()
        .events
        .iter()
        .skip(start_idx)
        .filter(|event| matches!(event.caused_by, Some(CausedBy::Action(id)) if id == action_id))
        .cloned()
        .collect()
}

fn summarize_action_events(events: &[WorldEvent]) -> Vec<ActionEventSummary> {
    events
        .iter()
        .filter_map(|event| match &event.body {
            WorldEventBody::Domain(DomainEvent::ActionAccepted { .. }) => None,
            WorldEventBody::Domain(DomainEvent::ActionRejected { reason, .. }) => {
                Some(ActionEventSummary {
                    kind: "action_rejected".to_string(),
                    detail: format_reject_reason(reason),
                })
            }
            WorldEventBody::Domain(DomainEvent::RestrictedStarterClaimGrantIssued {
                amount,
                issuance_reason,
                expires_at_epoch,
                ..
            }) => Some(ActionEventSummary {
                kind: "restricted_grant_issued".to_string(),
                detail: format!(
                    "amount={amount} issuance_reason={issuance_reason} expires_at_epoch={expires_at_epoch}"
                ),
            }),
            WorldEventBody::Domain(DomainEvent::RestrictedStarterClaimGrantRevoked {
                revoked_amount,
                revoke_reason,
                ..
            }) => Some(ActionEventSummary {
                kind: "restricted_grant_revoked".to_string(),
                detail: format!(
                    "revoked_amount={revoked_amount} revoke_reason={revoke_reason}"
                ),
            }),
            _ => None,
        })
        .collect()
}

fn find_action_rejection(events: &[WorldEvent]) -> Option<String> {
    events.iter().find_map(|event| match &event.body {
        WorldEventBody::Domain(DomainEvent::ActionRejected { reason, .. }) => {
            Some(format_reject_reason(reason))
        }
        _ => None,
    })
}

fn format_reject_reason(reason: &RejectReason) -> String {
    match reason {
        RejectReason::RuleDenied { notes } if !notes.is_empty() => notes.join(" | "),
        _ => serde_json::to_string(reason).unwrap_or_else(|_| format!("{reason:?}")),
    }
}

fn grant_snapshot_from_state(grant: &RestrictedStarterClaimGrantState) -> GrantSnapshot {
    GrantSnapshot {
        beneficiary_account_id: grant.beneficiary_account_id.clone(),
        issuer_id: grant.issuer_id.clone(),
        issuance_reason: grant.issuance_reason.clone(),
        source_treasury_bucket_id: grant.source_treasury_bucket_id.clone(),
        spend_scope: grant.spend_scope.clone(),
        issued_amount: into_u128(grant.issued_amount),
        issued_at_epoch: grant.issued_at_epoch,
        expires_at_epoch: grant.expires_at_epoch,
        status: grant_status_label(&grant.status).to_string(),
        status_updated_at_epoch: grant.status_updated_at_epoch,
        status_reason: grant.status_reason.clone(),
    }
}

fn grant_status_label(status: &RestrictedStarterClaimGrantStatus) -> &'static str {
    match status {
        RestrictedStarterClaimGrantStatus::Issued => "issued",
        RestrictedStarterClaimGrantStatus::Expired => "expired",
        RestrictedStarterClaimGrantStatus::Revoked => "revoked",
    }
}

#[path = "oasis7_liveops_grant_cli/render.rs"]
mod render;
#[cfg(test)]
#[path = "oasis7_liveops_grant_cli/tests.rs"]
mod tests;

use self::render::{
    print_help, render_issue_report, render_revoke_report, render_status_report, report_to_json,
};
