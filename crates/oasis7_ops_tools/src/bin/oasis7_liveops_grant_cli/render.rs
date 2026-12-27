use super::*;

pub(super) fn report_to_json(report: &CommandReport) -> serde_json::Value {
    match report {
        CommandReport::Issue(report) => serde_json::to_value(report).expect("encode issue report"),
        CommandReport::Revoke(report) => {
            serde_json::to_value(report).expect("encode revoke report")
        }
        CommandReport::Status(report) => {
            serde_json::to_value(report).expect("encode status report")
        }
    }
}

pub(super) fn render_issue_report(report: &IssueReport) -> String {
    let header = if report.rejection.is_some() {
        "issue rejected"
    } else if report.dry_run {
        "issue dry-run ok"
    } else {
        "issue ok"
    };
    let mut lines = vec![
        header.to_string(),
        format!("world_dir: {}", report.world_dir),
        format!("action_id: {}", report.action_id),
        format!("issuer_id: {}", report.issuer_account_id),
        format!("beneficiary_account_id: {}", report.beneficiary_account_id),
        format!("amount: {}", report.amount),
        format!("issuance_reason: {}", report.issuance_reason),
        format!("expires_at_epoch: {}", report.expires_at_epoch),
        format!(
            "ecosystem_treasury_balance_after: {}",
            report.ecosystem_treasury_balance_after
        ),
        format!(
            "restricted_claim_liveops_treasury_balance_after: {}",
            report.restricted_claim_liveops_treasury_balance_after
        ),
        format!(
            "beneficiary_restricted_balance_after: {}",
            report.beneficiary_restricted_balance_after
        ),
    ];
    if let Some(grant) = &report.beneficiary_grant {
        lines.push(format!("beneficiary_grant_status: {}", grant.status));
    }
    if let Some(rejection) = &report.rejection {
        lines.push(format!("rejection: {rejection}"));
    }
    for event in &report.action_events {
        lines.push(format!("event.{}: {}", event.kind, event.detail));
    }
    lines.join("\n")
}

pub(super) fn render_revoke_report(report: &RevokeReport) -> String {
    let header = if report.rejection.is_some() {
        "revoke rejected"
    } else if report.dry_run {
        "revoke dry-run ok"
    } else {
        "revoke ok"
    };
    let mut lines = vec![
        header.to_string(),
        format!("world_dir: {}", report.world_dir),
        format!("action_id: {}", report.action_id),
        format!("issuer_id: {}", report.issuer_account_id),
        format!("beneficiary_account_id: {}", report.beneficiary_account_id),
        format!("revoke_reason: {}", report.revoke_reason),
        format!(
            "ecosystem_treasury_balance_after: {}",
            report.ecosystem_treasury_balance_after
        ),
        format!(
            "restricted_claim_liveops_treasury_balance_after: {}",
            report.restricted_claim_liveops_treasury_balance_after
        ),
        format!(
            "beneficiary_restricted_balance_after: {}",
            report.beneficiary_restricted_balance_after
        ),
    ];
    if let Some(grant) = &report.beneficiary_grant {
        lines.push(format!("beneficiary_grant_status: {}", grant.status));
    }
    if let Some(rejection) = &report.rejection {
        lines.push(format!("rejection: {rejection}"));
    }
    for event in &report.action_events {
        lines.push(format!("event.{}: {}", event.kind, event.detail));
    }
    lines.join("\n")
}

pub(super) fn render_status_report(report: &StatusReport) -> String {
    let mut lines = vec![
        "status".to_string(),
        format!("world_dir: {}", report.world_dir),
        format!("current_tick: {}", report.current_tick),
        format!(
            "ecosystem_treasury_balance: {}",
            report.ecosystem_treasury_balance
        ),
        format!(
            "restricted_claim_liveops_treasury_balance: {}",
            report.restricted_claim_liveops_treasury_balance
        ),
        format!(
            "admin_registry_configured: {}",
            report.admin_registry_configured
        ),
        format!(
            "admin_account_ids: {}",
            if report.admin_account_ids.is_empty() {
                "(empty)".to_string()
            } else {
                report.admin_account_ids.join(", ")
            }
        ),
        format!("issuer_id: {}", report.issuer_account_id),
        format!(
            "issuer_is_allowlisted_admin: {}",
            report.issuer_is_allowlisted_admin
        ),
        format!(
            "issuer_has_signer_policy: {}",
            report.issuer_has_signer_policy
        ),
    ];
    if let Some(beneficiary_account_id) = &report.beneficiary_account_id {
        lines.push(format!("beneficiary_account_id: {beneficiary_account_id}"));
        lines.push(format!(
            "beneficiary_restricted_balance: {}",
            report.beneficiary_restricted_balance.unwrap_or(0)
        ));
        if let Some(grant) = &report.beneficiary_grant {
            lines.push(format!("beneficiary_grant_status: {}", grant.status));
            lines.push(format!("beneficiary_grant_amount: {}", grant.issued_amount));
            lines.push(format!(
                "beneficiary_grant_expires_at_epoch: {}",
                grant.expires_at_epoch
            ));
            lines.push(format!(
                "beneficiary_grant_issuance_reason: {}",
                grant.issuance_reason
            ));
        } else {
            lines.push("beneficiary_grant_status: (none)".to_string());
        }
    }
    lines.join("\n")
}

pub(super) fn print_help() {
    eprintln!("Usage:");
    eprintln!(
        "  oasis7_liveops_grant_cli issue --world-dir <dir> --beneficiary-account-id <account> --amount <n> --issuance-reason <reason> --expires-at-epoch <epoch> [--issuer-id <id>] [--dry-run] [--json]"
    );
    eprintln!(
        "  oasis7_liveops_grant_cli revoke --world-dir <dir> --beneficiary-account-id <account> --revoke-reason <reason> [--issuer-id <id>] [--dry-run] [--json]"
    );
    eprintln!(
        "  oasis7_liveops_grant_cli status --world-dir <dir> [--issuer-id <id>] [--beneficiary-account-id <account>] [--json]"
    );
    eprintln!();
    eprintln!("Notes:");
    eprintln!("  - default issuer_id is `{DEFAULT_ISSUER_ID}`");
    eprintln!(
        "  - this CLI is for daily liveops grant issue/revoke/status only; admin roster updates must continue to use controller-governed registry actions"
    );
}
