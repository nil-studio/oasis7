use super::*;
use std::fmt::Write;

#[derive(Clone, Copy)]
struct Labels(bool);
impl Labels {
    fn t(self, zh: &'static str, en: &'static str) -> &'static str {
        if self.0 { zh } else { en }
    }
    fn status(self, s: &Scope<'_>, at: u64) -> &'static str {
        match s.phase {
            None if s.available && s.opening.is_some() => self.t("待初始化", "Ready to initialize"),
            None if s.expires <= at => self.t("来源已过期", "Source expired"),
            None if !s.available => self.t("暂无空闲资源", "No available capacity"),
            None => self.t("可新增", "Available to create"),
            Some(Phase::Preparing) => self.t("准备中", "Preparing"),
            Some(Phase::Active) => self.t("已启用", "Active"),
            Some(Phase::Stopping) => self.t("停用中", "Stopping"),
            Some(Phase::Disabled) => self.t("已停用", "Disabled"),
            Some(Phase::Restoring) => self.t("恢复中", "Restoring"),
            Some(Phase::Blocked) => self.t("受限", "Blocked"),
            Some(Phase::Expired) => self.t("已过期", "Expired"),
        }
    }
    fn action(self, k: IntentKind) -> &'static str {
        match k {
            IntentKind::Initialize => self.t("初始化空目录", "Initialize empty directory"),
            IntentKind::Create => self.t("新增环境", "Create environment"),
            IntentKind::Stop => self.t("停用环境", "Stop environment"),
            IntentKind::Restore => self.t("恢复管理", "Restore administration"),
            IntentKind::Reconcile => self.t("核对原操作", "Check original operation"),
        }
    }
}

fn start(zh: bool) -> String {
    let l = Labels(zh);
    let mut html = view::start(zh);
    let _ = write!(
        html,
        r#"<nav><a href="{INDEX}">{}</a> · <a href="{COLLECTION}">{}</a></nav>"#,
        l.t("账号目录", "Account directory"),
        l.t("环境管理", "Manage environments")
    );
    html
}

fn title(html: &mut String, s: &Scope<'_>) {
    if let Some(first) = s.history.first()
        && let Action::Create { name, .. } = &first.intent.command.action
    {
        html.push_str("<bdi>");
        push_escaped(html, name);
        html.push_str("</bdi>");
    }
    let _ = write!(html, "<code>{}</code>", s.id);
}

pub(super) fn list(scopes: &[Scope<'_>], zh: bool, now: u64) -> String {
    let l = Labels(zh);
    let mut html = start(zh);
    let _ = write!(
        html,
        "<section><h2>{}</h2><p>{}</p></section><ul>",
        l.t("选择环境", "Choose an environment"),
        l.t(
            "仅显示你获准管理的环境。账号目录权限单独分配。",
            "Only your approved environments are listed. Directory access is granted separately."
        )
    );
    for s in scopes {
        let _ = write!(html, r#"<li><a href="{DETAIL}{}/lifecycle">"#, s.id);
        title(&mut html, s);
        let _ = write!(html, "</a><p>{}</p></li>", l.status(s, now));
    }
    html.push_str("</ul></main></body></html>");
    html
}

impl Session<'_> {
    fn form(&self, html: &mut String, s: &Scope<'_>, l: Labels) -> Outcome<()> {
        let Some((kind, _)) = s.next(self.time) else {
            html.push_str(l.t("<p>请联系运营者核对容量、期限和预算。此处不能扩容或续期。</p>",
                "<p>Ask the operator to check capacity, expiry and budget. This page cannot extend them.</p>"));
            return Ok(());
        };
        let op = if kind == IntentKind::Initialize {
            s.opening.as_ref().ok_or(INVALID)?.operation_id.clone()
        } else if kind == IntentKind::Reconcile {
            s.history
                .last()
                .ok_or(UNAVAILABLE)?
                .intent
                .command
                .operation_id
                .clone()
        } else {
            format!("gw-{:032x}", u128::from_be_bytes(random_id()?))
        };
        let ticket = self.ticket(s, op)?;
        let token = issue_csrf_token(&self.key, &ticket.context, &ticket.admin, self.time)?;
        let _ = write!(
            html,
            r#"<form method="post" action="{}" autocomplete="off">
<input type="hidden" name="environment" value="{}">
<input type="hidden" name="action" value="{}">
<input type="hidden" name="operation_id" value="{}">
<input type="hidden" name="expected_version" value="{}">
<input type="hidden" name="csrf_token" value="{}">"#,
            kind.path(s.id),
            s.id,
            kind.verb(),
            ticket.operation,
            ticket.version,
            token
        );
        match kind {
            IntentKind::Initialize => {
                let Action::Create {
                    max_calls,
                    expires_at_unix,
                    ..
                } = &s.opening.as_ref().ok_or(INVALID)?.action
                else {
                    return Err(INVALID);
                };
                let _ = write!(html, r#"<p><strong>{}</strong></p><p>{} {} · {} {}</p>
<label>{} <bdi>{}</bdi><input required name="confirm_environment" pattern="{}"></label>"#,
                    l.t("旧站必须已退役。新站从空目录开始，不继承账号、令牌、授权或会话。",
                        "The old site must already be retired. No accounts, tokens, grants or sessions carry over."),
                    l.t("每个调用者的调用上限", "Call limit per caller"), max_calls,
                    l.t("到期时间（Unix 秒）", "Expires (Unix seconds)"), expires_at_unix,
                    l.t("请输入环境 ID 确认", "Type the environment ID to confirm"), s.id, s.id);
            }
            IntentKind::Create => {
                let _=write!(html,r#"<p>{}</p>
<label>{}<input name="name" maxlength="128" required></label>
<label>{} (1–{})<input type="number" min="1" max="{}" name="max_calls" required></label>
<label>{} (≤ {})<input type="number" min="{}" max="{}" name="expires_at_unix" required></label>"#,
                    l.t("新环境使用空目录，不自动分配账号或消费权限。","Starts with an empty directory and no automatic account or consumer grants."),
                    l.t("环境名称","Environment name"),l.t("每个调用者的调用上限","Call limit per caller"),s.max_calls,s.max_calls,
                    l.t("到期时间，Unix 秒","Expiry in Unix seconds"),s.expires,self.time.saturating_add(1),s.expires);
            }
            IntentKind::Stop | IntentKind::Restore => {
                let warning = if kind == IntentKind::Stop {
                    l.t("停用会使现有消费凭据、授权和会话失效。用量与历史保留。","Stopping retires consumer credentials, grants and sessions. Usage and history are retained.")
                } else {
                    l.t("仅恢复管理。消费需要新凭据和新授权，原用量和期限保留。","Restores administration only. Consumption requires new credentials and grants. Usage and expiry are unchanged.")
                };
                let _ = write!(
                    html,
                    r#"<p>{warning}</p><label>{} <bdi>{}</bdi><input required name="confirm_environment" pattern="{}"></label>"#,
                    l.t("请输入环境 ID 确认", "Type the environment ID to confirm"),
                    s.id,
                    s.id
                );
            }
            IntentKind::Reconcile => {
                html.push_str(l.t("<p>尚未收到匹配回执。核对只查询原操作，不会重发或改派。</p>",
                    "<p>No matching receipt yet. This checks the original operation without resending or reallocating it.</p>"));
            }
        }
        let _ = write!(
            html,
            "<button type=\"submit\">{}</button></form>",
            l.action(kind)
        );
        Ok(())
    }

    pub(super) fn detail(&self, id: &str, zh: bool, receipt: Option<&Receipt>) -> Outcome<Output> {
        let scopes = self.scopes()?;
        let s = scopes.iter().find(|s| s.id == id).ok_or(NOT_FOUND)?;
        let l = Labels(zh);
        let mut html = start(zh);
        let _ = write!(
            html,
            r#"<p><a data-lifecycle href="{DETAIL}{id}/lifecycle">{}</a></p>"#,
            l.t("刷新环境状态", "Refresh environment status")
        );
        html.push_str("<section><h2>");
        title(&mut html, s);
        let _ = write!(
            html,
            "</h2><p><strong>{}</strong></p><p>{} <bdi>{}</bdi></p>",
            l.status(s, self.time),
            l.t("身份来源", "Identity source"),
            s.source
        );
        if let Some(first) = s.history.first()
            && let Action::Create {
                max_calls,
                expires_at_unix,
                ..
            } = &first.intent.command.action
        {
            let _ = write!(
                html,
                "<p>{} {} · {} {}</p>",
                l.t("调用上限", "Call limit"),
                max_calls,
                l.t("到期时间（Unix 秒）", "Expires (Unix seconds)"),
                expires_at_unix
            );
        }
        if let Some(r) = receipt {
            let label = if r.confirmed_version.is_some() {
                l.t("操作已确认", "Operation confirmed")
            } else {
                l.t("结果待核对", "Awaiting confirmation")
            };
            let _ = write!(
                html,
                r#"<p role="status">{label}<code>{}</code></p>"#,
                r.operation_id
            );
        }
        if s.phase == Some(Phase::Stopping) {
            html.push_str(l.t(
                "<p><strong>停用尚未确认，直连消费可能仍然可用。</strong></p>",
                "<p><strong>Stop is unconfirmed. Direct consumption may still work.</strong></p>",
            ));
        }
        self.form(&mut html, s, l)?;
        html.push_str("</section>");
        if !s.history.is_empty() {
            audit(&mut html, s, l);
        }
        html.push_str("</main></body></html>");
        Ok(Output {
            status: receipt.map_or(200, Receipt::status),
            body: html,
            html: true,
        })
    }
}

fn audit(html: &mut String, s: &Scope<'_>, l: Labels) {
    let _ = write!(
        html,
        "<section><h2>{}</h2><table><thead><tr>",
        l.t("环境操作记录", "Environment history")
    );
    for heading in [
        l.t("操作与操作号", "Action and operation ID"),
        l.t("操作者", "Operator"),
        l.t("提交时间（Unix 秒）", "Submitted (Unix seconds)"),
        l.t("版本变化", "Version change"),
        l.t("结果", "Result"),
    ] {
        let _ = write!(html, "<th scope=\"col\">{heading}</th>");
    }
    html.push_str("</tr></thead><tbody>");
    for record in s.history.iter().rev() {
        let i = &record.intent;
        let c = &i.command;
        let kind = match c.action {
            Action::Create { .. } if super::super::model::replacement::reserved(&c.environment) => {
                IntentKind::Initialize
            }
            Action::Create { .. } => IntentKind::Create,
            Action::Restore {} => IntentKind::Restore,
            Action::Stop {} => IntentKind::Stop,
        };
        let _ = write!(
            html,
            "<tr><td>{}<code>{}</code></td><td><bdi>",
            l.action(kind),
            c.operation_id
        );
        push_escaped(html, &i.issuer);
        html.push_str("</bdi><code><bdi>");
        push_escaped(html, &i.subject);
        let _ = write!(
            html,
            "</bdi></code></td><td>{}</td><td>{} → ",
            i.accepted_at, c.expected_version
        );
        match record.outcome {
            ResultState::Confirmed {
                version, at_unix, ..
            } => {
                let _ = write!(
                    html,
                    "{version}</td><td>{} {at_unix}",
                    l.t("已确认", "Confirmed")
                );
            }
            ResultState::Pending {} => html.push_str(l.t("?</td><td>待核对", "?</td><td>Pending")),
            ResultState::Blocked { reason } => {
                use super::super::model::Failure::*;
                html.push_str("?</td><td>");
                html.push_str(match reason {
                    SiteNotBlank => l.t("站点非空", "Site not empty"),
                    KeysUnavailable => l.t("密钥不可用", "Keys unavailable"),
                    PolicyMismatch => l.t("策略不匹配", "Policy mismatch"),
                    HistoryUnavailable => l.t("历史不可用", "History unavailable"),
                });
            }
        }
        html.push_str("</td></tr>");
    }
    html.push_str("</tbody></table></section>");
}
