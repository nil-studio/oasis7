//! Render only validated projections and server-generated fields. Submitted values
//! (including failed credentials) are never used to repopulate a form.
use super::{
    AuditAction, AuditReceipt, DETAIL, DirectoryLocale, Outcome, Output, Selection, now, random_id,
    write,
};
use crate::account_service::{
    admin::environments::{INDEX, view},
    admin_view::{push_escaped, render_grants_section},
    dynamic::NonSecretGrantEntry,
    metadata::DirectorySnapshot,
};
use std::fmt::Write;

struct Labels(bool);
impl Labels {
    fn text(&self, cn: &'static str, en: &'static str) -> &'static str {
        if self.0 { cn } else { en }
    }

    fn action(&self, action: AuditAction) -> &'static str {
        use AuditAction::*;
        match action {
            CreateAccount => self.text("登记账号", "Register account"),
            UpdateAlias => self.text("修改别名", "Rename account"),
            RotateCredential => self.text("轮换凭据", "Rotate credential"),
            SetAccountDisabled => self.text("停用或启用账号", "Disable or enable account"),
            UpsertGrant => self.text("新增授权或缩短有效期", "Issue or shorten grant"),
            SetGrantEnabled => self.text("永久撤销授权", "Revoke grant permanently"),
            MigrateFromStatic => unreachable!(),
        }
    }

    fn header(&self, selection: &Selection<'_>) -> String {
        let mut html = view::start(self.0);
        let back = self.text("切换环境", "Switch environment");
        let _ = write!(html, r#"<nav><a href="{INDEX}">{back}</a></nav><section>"#);
        view::summary(&mut html, selection.env, selection.role, self.0);
        html
    }

    fn field(&self, html: &mut String, name: &str, action: AuditAction) -> Outcome<()> {
        let label = match name {
            "account_ref" => self.text("账号引用", "Account reference"),
            "account_id" => self.text("账号 ID", "Account ID"),
            "alias" => self.text("别名", "Alias"),
            "provider" => self.text("提供方", "Provider"),
            "sealed_material" => self.text("新凭据（仅提交一次）", "New credential (write only)"),
            "grant_ref" => self.text("授权引用", "Grant reference"),
            "caller_id" => self.text("调用者 ID", "Caller ID"),
            "expires_at_unix" => {
                self.text("授权到期时间（Unix 秒）", "Grant expiry (Unix seconds)")
            }
            "confirm_environment" => {
                self.text("输入 production 确认正式环境", "Type production to confirm")
            }
            "disabled" => {
                html.push_str(self.text(
                    "<p>如需永久撤销授权，请单独执行撤销操作。</p>",
                    "<p>Revoke grants separately to retire them permanently.</p>",
                ));
                let label = self.text("账号状态", "Account status");
                let off = self.text(
                    "停用（旧会话失效，保留授权）",
                    "Disable without revoking grants (ends sessions)",
                );
                let on = self.text(
                    "启用（未撤销且未到期的授权可再次生效）",
                    "Enable (unexpired active grants can be used again)",
                );
                let _ = write!(
                    html,
                    r#"<label>{label}<select name="disabled" required><option value=""></option><option value="true">{off}</option><option value="false">{on}</option></select></label>"#
                );
                return Ok(());
            }
            "enabled" => {
                let enabled = action == AuditAction::UpsertGrant;
                let _ = write!(
                    html,
                    r#"<input type="hidden" name="enabled" value="{enabled}">"#
                );
                return Ok(());
            }
            _ => return Err("invalid_arguments"),
        };
        let attrs = match name {
            "sealed_material" => r#"type="password" autocomplete="new-password" maxlength="5120""#,
            "expires_at_unix" => r#"inputmode="numeric" pattern="[1-9][0-9]*" maxlength="20""#,
            "confirm_environment" => r#"pattern="production" autocomplete="off""#,
            _ => r#"maxlength="128""#,
        };
        let _ = write!(
            html,
            r#"<label>{label}<input name="{name}" {attrs} required></label>"#
        );
        Ok(())
    }

    fn card(&self, html: &mut String, form: write::Form) -> Outcome<()> {
        let id = form.environment;
        let op = form.operation_id;
        let action = form.action.as_str();
        let generation = form.expected_generation;
        let csrf = form.csrf_token;
        let label = self.action(form.action);
        let confirm = self.text("确认", "Confirm");
        let number = self.text("操作号", "Operation ID");
        let _ = write!(
            html,
            r#"<details><summary>{label}</summary>
<form method="post" action="{DETAIL}{id}" autocomplete="off">
<input type="hidden" name="action" value="{action}">
<input type="hidden" name="environment" value="{id}">
<input type="hidden" name="operation_id" value="{op}">
<input type="hidden" name="expected_generation" value="{generation}">
<input type="hidden" name="csrf_token" value="{csrf}">
<p>{number} <code>{op}</code></p>"#
        );
        for name in write::action_fields(form.action)? {
            self.field(html, name, form.action)?;
        }
        if id == "production" {
            self.field(html, "confirm_environment", form.action)?;
        }
        let _ = write!(
            html,
            r#"<button type="submit">{confirm} · {label} · {id}</button></form></details>"#
        );
        Ok(())
    }
}

pub(super) fn detail(
    selection: &Selection<'_>,
    locale: DirectoryLocale,
    directory: &DirectorySnapshot,
    controls: Option<(String, Vec<NonSecretGrantEntry>)>,
    export: bool,
) -> Outcome<String> {
    use AuditAction::*;
    let l = Labels(matches!(locale, DirectoryLocale::Chinese));
    let mut html = l.header(selection);
    let id = &selection.env.id;
    if export {
        let label = l.text("导出非秘密清单", "Export non-secret manifest");
        let _ = write!(
            html,
            r#"<a href="{DETAIL}{id}/export" download="{id}.json">{label} · {id}</a>"#
        );
    }
    if controls.is_none() {
        html.push_str(l.text("<p>当前目录只读</p>", "<p>Read-only directory</p>"));
    }
    html.push_str("</section>");
    html.push_str(&directory.render_readonly_html(locale));
    if let Some((key, grants)) = controls {
        render_grants_section(&mut html, &grants, l.0);
        html.push_str(l.text("<section><h2>账号与授权</h2><p>提交前请核对目标和对象，并保存操作号。超时后先查回执。</p>",
        "<section><h2>Accounts and grants</h2><p>Check the environment and object. Save the operation ID and check its receipt after a timeout.</p>"));
        for action in [
            CreateAccount,
            UpdateAlias,
            RotateCredential,
            SetAccountDisabled,
            UpsertGrant,
            SetGrantEnabled,
        ] {
            let form = selection.issue_form(
                &key,
                action,
                directory.policy_generation(),
                random_id()?,
                now(),
            )?;
            l.card(&mut html, form)?;
        }
        html.push_str("</section>");
    }
    let lookup = l.text("核对操作回执", "Check receipt");
    let hint = l.text(
        "将操作号附在此路径后打开",
        "Append the operation ID to this path",
    );
    let label = l.text("操作号", "Operation ID");
    let _ = write!(
        html,
        r#"<section><h2>{lookup}</h2><div id="receipt" hidden>
<label>{label}<input autocomplete="off" maxlength="35" required pattern="gw-[a-f0-9]{{32}}"></label>
<button type="button">{lookup}</button></div>
<noscript><p>{hint}</p><code>{DETAIL}{id}/receipts/</code></noscript></section></main></body></html>"#
    );
    Ok(html)
}

pub(super) enum Status {
    Committed(AuditReceipt),
    Rejected(String),
    Pending,
}

pub(super) fn outcome(
    selection: &Selection<'_>,
    locale: DirectoryLocale,
    op: &str,
    status: Status,
) -> Output {
    let l = Labels(matches!(locale, DirectoryLocale::Chinese));
    let mut html = l.header(selection);
    let id = &selection.env.id;
    let (title, code) = match &status {
        Status::Committed(_) => (l.text("已提交", "Committed"), 200),
        Status::Rejected(_) => (l.text("本次提交被拒绝", "Submission rejected"), 409),
        Status::Pending => (
            l.text(
                "结果待核对，请勿重复提交",
                "Unconfirmed. Check the receipt before retrying.",
            ),
            202,
        ),
    };
    let _ = write!(html, "<h2>{title}</h2><code>{op}</code>");
    match status {
        Status::Committed(r) => {
            let _ = write!(html, "<p>{} · <bdi>", l.action(r.action));
            push_escaped(&mut html, &r.target_ref);
            let _ = write!(
                html,
                "</bdi> · {} → {}</p>",
                r.from_generation, r.to_generation
            );
        }
        Status::Rejected(reason) => push_escaped(&mut html, &reason),
        Status::Pending => {}
    }
    let check = l.text("核对原操作回执", "Check original receipt");
    let back = l.text("返回目录", "Back to directory");
    let _ = write!(
        html,
        r#"<p><a href="{DETAIL}{id}/receipts/{op}">{check}</a></p>
<a href="{DETAIL}{id}">{back} · {id}</a></section></main></body></html>"#
    );
    Output {
        body: html,
        status: code,
        html: true,
    }
}
