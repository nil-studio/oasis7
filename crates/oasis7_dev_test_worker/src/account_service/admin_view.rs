//! Bilingual, script-free, responsive (1440px / 360px) administrator directory management HTML.
//! Reuses `DirectorySnapshot::render_readonly_html` and emits zero secret names, values, or session refs.
use super::{
    dynamic::{AuditReceipt, NonSecretGrantEntry, ReceiptLookup},
    metadata::{DirectoryLocale, DirectorySnapshot},
};

pub(super) enum AdminBanner {
    Committed(AuditReceipt),
    AlreadyCommitted(AuditReceipt),
    ReceiptCheck(ReceiptLookup),
    Rejected { code: &'static str },
    UnknownOutcome { code: &'static str },
}

pub(super) struct AdminPageModel<'a> {
    pub locale: DirectoryLocale,
    pub environment: &'a str,
    pub service_id: &'a str,
    pub admin_principal: &'a str,
    pub dynamic_active: bool,
    pub state_initialized: bool,
    pub policy_generation: u64,
    pub platform_generation: u64,
    pub expires_at_unix: u64,
    pub max_calls: u64,
    pub sealed_vault_configured: bool,
    pub csrf_token: &'a str,
    pub suggested_operation_id: &'a str,
    pub directory: &'a DirectorySnapshot,
    pub callers: &'a [String],
    pub grants: &'a [NonSecretGrantEntry],
    pub audit: &'a [AuditReceipt],
    pub banner: Option<AdminBanner>,
}

const STYLE: &str = "*,*::before,*::after{box-sizing:border-box}\
body{font:15px/1.6 system-ui,-apple-system,sans-serif;max-width:1160px;margin:0 auto;padding:20px 16px 48px;color:#142823;background:#f4f8f6}\
header,section,.banner{background:#fff;border:1px solid #cfe0d8;border-radius:12px;padding:18px;margin:0 0 16px}\
h1{font-size:1.35rem;margin:0 0 6px}h2{font-size:1.1rem;margin:0 0 10px}h3{font-size:1rem;margin:0 0 8px}\
p{margin:6px 0}.meta{display:grid;grid-template-columns:repeat(auto-fit,minmax(210px,1fr));gap:10px;margin-top:12px}\
.chip{background:#edf5f1;border-radius:8px;padding:8px 10px;font-size:.9rem;overflow-wrap:anywhere}\
.bar{display:flex;flex-wrap:wrap;gap:10px;align-items:center;justify-content:space-between}\
a.btn,button{display:inline-block;font:inherit;font-weight:600;padding:8px 14px;border-radius:8px;border:1px solid #0b6b56;background:#0b6b56;color:#fff;text-decoration:none;cursor:pointer}\
a.btn.alt{background:#fff;color:#0b6b56}\
.grid{display:grid;grid-template-columns:repeat(auto-fit,minmax(290px,1fr));gap:14px}\
form.card{border:1px solid #d7e6df;border-radius:10px;padding:14px;background:#fafdfb}\
label{display:block;font-size:.88rem;font-weight:600;margin:8px 0 4px}\
input,select,textarea{width:100%;font:inherit;padding:7px 9px;border:1px solid #b8cec4;border-radius:6px;background:#fff;color:#142823}\
textarea{min-height:64px;resize:vertical}form button{margin-top:12px;width:100%}\
.table-wrap{width:100%;overflow-x:auto;-webkit-overflow-scrolling:touch}\
table{width:100%;border-collapse:collapse;font-size:.9rem;min-width:520px}\
caption{text-align:left;font-weight:600;margin-bottom:8px;color:#2c4a42}\
th,td{text-align:left;padding:8px 10px;border-bottom:1px solid #e1ece7;vertical-align:top;overflow-wrap:anywhere}\
th{background:#f0f6f3;font-weight:600}\
.banner.ok{border-color:#1c7c54;background:#eaf7f0}.banner.warn{border-color:#b7791f;background:#fef9e7}.banner.err{border-color:#c53030;background:#fff5f5}\
code{background:#e7f0ec;padding:2px 5px;border-radius:4px;font-size:.88em}";

fn tr<'a>(zh: bool, zh_s: &'a str, en_s: &'a str) -> &'a str {
    if zh { zh_s } else { en_s }
}

fn receipt_summary(r: &AuditReceipt) -> String {
    format!(
        "#{} op={} action={} target={} gen {}→{}",
        r.seq,
        r.operation_id,
        r.action.as_str(),
        r.target_ref,
        r.from_generation,
        r.to_generation
    )
}

pub(super) fn render_admin_page(model: &AdminPageModel<'_>) -> String {
    let zh = matches!(model.locale, DirectoryLocale::Chinese);
    let mut html = String::with_capacity(12288);
    html.push_str("<!doctype html><html lang=\"");
    html.push_str(tr(zh, "zh-CN", "en"));
    html.push_str("\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>");
    html.push_str(tr(
        zh,
        "Oasis7 账号目录在线管理",
        "Oasis7 Account Directory Administration",
    ));
    html.push_str("</title><style>");
    html.push_str(STYLE);
    html.push_str("</style></head><body><header><div class=\"bar\"><div><h1>");
    html.push_str(tr(
        zh,
        "Oasis7 账号服务在线管理",
        "Oasis7 Account Service Administration",
    ));
    html.push_str("</h1><p>");
    html.push_str(tr(
        zh,
        "独立管理员边界 · 仅展示与导出非秘密元数据，原始凭据与消费者会话引用绝不导出",
        "Independent administrator boundary · Non-secret metadata only; raw credentials and session refs are never exported",
    ));
    html.push_str("</p></div><div class=\"bar\"><a class=\"btn alt\" href=\"/accounts/admin?lang=");
    html.push_str(tr(zh, "en", "zh"));
    html.push_str("\">");
    html.push_str(tr(zh, "English", "中文"));
    html.push_str("</a><a class=\"btn\" href=\"/accounts/admin/export\">");
    html.push_str(tr(zh, "导出无秘密清单 JSON", "Export Non-Secret JSON"));
    html.push_str("</a></div></div><div class=\"meta\">");
    push_chip(&mut html, tr(zh, "环境", "Environment"), model.environment);
    push_chip(&mut html, tr(zh, "服务 ID", "Service ID"), model.service_id);
    let mode_text = if model.dynamic_active {
        tr(
            zh,
            "DO 动态目录（唯一事实源）",
            "DO Dynamic Directory (Authoritative)",
        )
    } else {
        tr(
            zh,
            "静态策略（待受控迁移）",
            "Static Policy (Pre-Migration)",
        )
    };
    push_chip(&mut html, tr(zh, "权威模式", "Authority Mode"), mode_text);
    push_chip(
        &mut html,
        tr(zh, "目录版本 / 平台版本", "Directory / Platform Gen"),
        &format!(
            "{} / {}",
            model.policy_generation, model.platform_generation
        ),
    );
    push_chip(
        &mut html,
        tr(zh, "服务到期 / 累计上限", "Service Expiry / Max Calls"),
        &format!("{} / {}", model.expires_at_unix, model.max_calls),
    );
    push_chip(
        &mut html,
        tr(zh, "当前管理员", "Administrator"),
        model.admin_principal,
    );
    html.push_str("</div></header>");

    if let Some(banner) = &model.banner {
        render_banner(&mut html, banner, zh);
    }
    html.push_str("<div class=\"table-wrap\">");
    html.push_str(&model.directory.render_readonly_html(model.locale));
    html.push_str("</div>");
    render_grants_section(&mut html, model.grants, zh);
    render_management_forms(&mut html, model, zh);
    render_audit_section(&mut html, model.audit, zh);
    html.push_str("</body></html>");
    html
}

fn push_banner_box(html: &mut String, kind: &str, role: &str, title: &str, body: &str, code: bool) {
    html.push_str("<div class=\"banner ");
    html.push_str(kind);
    html.push_str("\" role=\"");
    html.push_str(role);
    html.push_str("\"><strong>");
    html.push_str(title);
    html.push_str("</strong> ");
    if code {
        html.push_str("<code>");
        push_escaped(html, body);
        html.push_str("</code></div>");
    } else {
        push_escaped(html, body);
        html.push_str("</div>");
    }
}

fn render_banner(html: &mut String, banner: &AdminBanner, zh: bool) {
    match banner {
        AdminBanner::Committed(r) => push_banner_box(
            html,
            "ok",
            "status",
            tr(
                zh,
                "变更已提交（持久回执）：",
                "Mutation committed (durable receipt): ",
            ),
            &receipt_summary(r),
            false,
        ),
        AdminBanner::AlreadyCommitted(r) => push_banner_box(
            html,
            "ok",
            "status",
            tr(
                zh,
                "操作已完成（幂等回执命中，未重复执行）：",
                "Already committed (idempotent receipt matched, not re-applied): ",
            ),
            &receipt_summary(r),
            false,
        ),
        AdminBanner::ReceiptCheck(ReceiptLookup::Committed { receipt }) => push_banner_box(
            html,
            "ok",
            "status",
            tr(zh, "回执核对：已提交 ", "Receipt lookup: committed "),
            &receipt_summary(receipt),
            false,
        ),
        AdminBanner::ReceiptCheck(ReceiptLookup::NotCommitted {
            policy_generation,
            dynamic_active,
        }) => push_banner_box(
            html,
            "warn",
            "status",
            tr(
                zh,
                "回执核对：未发现已提交记录 ",
                "Receipt lookup: no committed receipt found ",
            ),
            &format!("(current_generation={policy_generation}, dynamic_active={dynamic_active})"),
            false,
        ),
        AdminBanner::Rejected { code } => push_banner_box(
            html,
            "err",
            "alert",
            tr(
                zh,
                "请求已拒绝（原状态保持不变）：",
                "Request rejected (state unchanged): ",
            ),
            code,
            true,
        ),
        AdminBanner::UnknownOutcome { code } => push_banner_box(
            html,
            "warn",
            "alert",
            tr(
                zh,
                "结果未知（请先按操作 ID 核对持久回执，勿盲目重做）：",
                "Outcome unknown (check durable receipt by operation ID before retrying): ",
            ),
            code,
            true,
        ),
    }
}

pub(super) fn render_grants_section(html: &mut String, grants: &[NonSecretGrantEntry], zh: bool) {
    html.push_str("<section><h2>");
    html.push_str(tr(
        zh,
        "有限消费者授权（无秘密视图）",
        "Bounded Consumer Grants (Non-Secret)",
    ));
    html.push_str("</h2>");
    if grants.is_empty() {
        html.push_str("<p>");
        html.push_str(tr(zh, "暂无授权记录", "No grants"));
        html.push_str("</p></section>");
        return;
    }
    html.push_str("<div class=\"table-wrap\"><table><caption>");
    html.push_str(tr(
        zh,
        "当前授权与高水位版本",
        "Current grants and authorization versions",
    ));
    html.push_str("</caption><thead><tr>");
    let headers = if zh {
        [
            "授权引用",
            "消费者",
            "账号引用",
            "授权版本",
            "到期 Unix 秒",
            "状态",
        ]
    } else {
        [
            "Grant ref",
            "Caller",
            "Account ref",
            "Auth version",
            "Expires (Unix)",
            "Status",
        ]
    };
    for h in headers {
        html.push_str("<th scope=\"col\">");
        html.push_str(h);
        html.push_str("</th>");
    }
    html.push_str("</tr></thead><tbody>");
    for g in grants {
        html.push_str("<tr>");
        for col in [
            g.grant_ref.as_str(),
            g.caller_id.as_str(),
            g.account_ref.as_str(),
            &g.authorization_version.to_string(),
            &g.expires_at_unix.to_string(),
            if g.enabled {
                tr(zh, "有效", "Enabled")
            } else {
                tr(zh, "已停用/退休", "Disabled/Retired")
            },
        ] {
            push_td(html, col);
        }
        html.push_str("</tr>");
    }
    html.push_str("</tbody></table></div></section>");
}

fn render_management_forms(html: &mut String, m: &AdminPageModel<'_>, zh: bool) {
    html.push_str("<section><h2>");
    html.push_str(tr(
        zh,
        "增量维护与回执核对",
        "Incremental Maintenance & Receipt Verification",
    ));
    html.push_str("</h2><div class=\"grid\">");
    if !m.dynamic_active {
        html.push_str("<form class=\"card\" method=\"post\" action=\"/accounts/admin\"><h3>");
        html.push_str(tr(
            zh,
            "受控迁移至 DO 动态目录",
            "Controlled Cutover to DO Dynamic Directory",
        ));
        html.push_str("</h3><p>");
        let note = if !m.state_initialized {
            tr(
                zh,
                "当前 DO 尚未初始化静态基线状态；缺失状态禁止以迁移代替初始化。",
                "Static DO baseline state is not initialized yet; missing state cannot be migrated.",
            )
        } else {
            tr(
                zh,
                "保留当前 service_id、累计额度、会话、关闭墓碑与静态凭据引用，切换后静态目录写路径永久停用。",
                "Preserves service_id, cumulative usage, active sessions, closed tombstones, and static secret bindings; retires static directory writes.",
            )
        };
        html.push_str(note);
        html.push_str("</p>");
        push_hidden_common(html, m, "migrate", "op-migrate");
        push_submit(
            html,
            tr(
                zh,
                "执行受控迁移并写入持久标记",
                "Execute Controlled Migration",
            ),
        );
    } else {
        html.push_str("<form class=\"card\" method=\"post\" action=\"/accounts/admin\"><h3>");
        html.push_str(tr(zh, "登记新账号", "Register Account"));
        html.push_str("</h3>");
        push_hidden_common(html, m, "create_account", "op-create");
        push_input(
            html,
            "account_ref",
            tr(zh, "账号引用 (account_ref)", "Account ref"),
            "",
        );
        push_input(
            html,
            "account_id",
            tr(zh, "真实账号 ID (account_id)", "Account ID"),
            "",
        );
        push_input(html, "alias", tr(zh, "显示别名", "Alias"), "");
        push_input(
            html,
            "provider",
            tr(
                zh,
                "提供方 (如 generic / oasis7)",
                "Provider (e.g. generic / oasis7)",
            ),
            "generic",
        );
        push_input(
            html,
            "environment",
            tr(zh, "所属环境", "Environment"),
            m.environment,
        );
        push_credential_inputs(html, m.sealed_vault_configured, zh);
        push_submit(html, tr(zh, "提交新账号", "Create Account"));

        html.push_str("<form class=\"card\" method=\"post\" action=\"/accounts/admin\"><h3>");
        html.push_str(tr(zh, "修改账号别名", "Update Alias"));
        html.push_str("</h3>");
        push_hidden_common(html, m, "update_alias", "op-alias");
        push_input(
            html,
            "account_ref",
            tr(zh, "目标账号引用", "Account ref"),
            "",
        );
        push_input(
            html,
            "alias",
            tr(
                zh,
                "新别名（不影响既有会话与用量）",
                "New alias (preserves sessions & usage)",
            ),
            "",
        );
        push_submit(html, tr(zh, "更新别名", "Update Alias"));

        html.push_str("<form class=\"card\" method=\"post\" action=\"/accounts/admin\"><h3>");
        html.push_str(tr(zh, "停用 / 启用账号", "Disable / Enable Account"));
        html.push_str("</h3>");
        push_hidden_common(html, m, "set_account_disabled", "op-status");
        push_input(
            html,
            "account_ref",
            tr(zh, "目标账号引用", "Account ref"),
            "",
        );
        push_bool_select(
            html,
            "disabled",
            tr(zh, "目标状态", "Target status"),
            (
                "true",
                tr(
                    zh,
                    "停用（立即阻断准入并递进授权版本）",
                    "Disable (blocks admission & bumps grant version)",
                ),
            ),
            (
                "false",
                tr(
                    zh,
                    "恢复启用（旧会话仍保持失效）",
                    "Enable (old sessions remain invalidated)",
                ),
            ),
        );
        push_submit(html, tr(zh, "提交状态变更", "Apply Account Status"));

        html.push_str("<form class=\"card\" method=\"post\" action=\"/accounts/admin\"><h3>");
        html.push_str(tr(zh, "轮换账号凭据", "Rotate Account Credential"));
        html.push_str("</h3>");
        push_hidden_common(html, m, "rotate_credential", "op-rotate");
        push_input(
            html,
            "account_ref",
            tr(zh, "目标账号引用", "Account ref"),
            "",
        );
        push_credential_inputs(html, m.sealed_vault_configured, zh);
        push_submit(html, tr(zh, "轮换凭据并废止旧会话", "Rotate Credential"));

        html.push_str("<form class=\"card\" method=\"post\" action=\"/accounts/admin\"><h3>");
        html.push_str(tr(
            zh,
            "新增或收缩有限授权",
            "Create or Tighten Bounded Grant",
        ));
        html.push_str("</h3>");
        push_hidden_common(html, m, "upsert_grant", "op-grant");
        push_input(
            html,
            "grant_ref",
            tr(zh, "授权引用 (grant_ref)", "Grant ref"),
            "",
        );
        html.push_str("<label>");
        html.push_str(tr(zh, "消费者 (caller_id)", "Consumer caller_id"));
        if m.callers.is_empty() {
            html.push_str("<input name=\"caller_id\" required autocomplete=\"off\">");
        } else {
            html.push_str("<select name=\"caller_id\">");
            for caller in m.callers {
                html.push_str("<option value=\"");
                push_escaped(html, caller);
                html.push_str("\">");
                push_escaped(html, caller);
                html.push_str("</option>");
            }
            html.push_str("</select>");
        }
        html.push_str("</label>");
        push_input(
            html,
            "account_ref",
            tr(zh, "账号引用 (account_ref)", "Account ref"),
            "",
        );
        push_input(
            html,
            "expires_at_unix",
            tr(
                zh,
                "到期 Unix 秒（不可超过服务上限）",
                "Expires Unix sec (<= service limit)",
            ),
            &m.expires_at_unix.to_string(),
        );
        push_bool_select(
            html,
            "enabled",
            tr(zh, "授权开关", "Grant state"),
            ("true", tr(zh, "启用", "Enabled")),
            (
                "false",
                tr(zh, "撤销/退休（不可原地复活）", "Revoke/Retire (permanent)"),
            ),
        );
        push_submit(html, tr(zh, "提交授权变更", "Save Bounded Grant"));
    }

    html.push_str("<form class=\"card\" method=\"get\" action=\"/accounts/admin\"><h3>");
    html.push_str(tr(
        zh,
        "按操作 ID 核对持久回执",
        "Verify Durable Operation Receipt",
    ));
    html.push_str("</h3><input type=\"hidden\" name=\"lang\" value=\"");
    html.push_str(tr(zh, "zh", "en"));
    html.push_str("\">");
    push_input(
        html,
        "receipt",
        tr(zh, "操作 ID (operation_id)", "Operation ID"),
        "",
    );
    push_submit(html, tr(zh, "查询回执状态", "Check Receipt"));
    html.push_str("</div></section>");
}

fn render_audit_section(html: &mut String, audit: &[AuditReceipt], zh: bool) {
    html.push_str("<section><h2>");
    html.push_str(tr(
        zh,
        "变更审计回执（无秘密）",
        "Non-Secret Change Audit Receipts",
    ));
    html.push_str("</h2>");
    if audit.is_empty() {
        html.push_str("<p>");
        html.push_str(tr(
            zh,
            "暂无动态目录变更记录",
            "No dynamic directory audit receipts yet",
        ));
        html.push_str("</p></section>");
        return;
    }
    html.push_str("<div class=\"table-wrap\"><table><caption>");
    html.push_str(tr(
        zh,
        "已提交的权威变更历史",
        "Committed authoritative directory mutations",
    ));
    html.push_str("</caption><thead><tr>");
    let headers = if zh {
        [
            "序号",
            "操作 ID",
            "动作",
            "目标",
            "版本演进",
            "管理员",
            "时间戳",
        ]
    } else {
        [
            "Seq",
            "Operation ID",
            "Action",
            "Target",
            "Generation",
            "Actor",
            "Timestamp",
        ]
    };
    for h in headers {
        html.push_str("<th scope=\"col\">");
        html.push_str(h);
        html.push_str("</th>");
    }
    html.push_str("</tr></thead><tbody>");
    for r in audit.iter().rev() {
        html.push_str("<tr>");
        for col in [
            &r.seq.to_string(),
            r.operation_id.as_str(),
            r.action.as_str(),
            r.target_ref.as_str(),
            &format!("{} → {}", r.from_generation, r.to_generation),
            r.actor.as_str(),
            &r.at_unix.to_string(),
        ] {
            push_td(html, col);
        }
        html.push_str("</tr>");
    }
    html.push_str("</tbody></table></div></section>");
}

fn push_bool_select(
    html: &mut String,
    name: &str,
    label: &str,
    opt_a: (&str, &str),
    opt_b: (&str, &str),
) {
    html.push_str("<label>");
    push_escaped(html, label);
    html.push_str("<select name=\"");
    push_escaped(html, name);
    html.push_str("\">");
    for (val, text) in [opt_a, opt_b] {
        html.push_str("<option value=\"");
        push_escaped(html, val);
        html.push_str("\">");
        push_escaped(html, text);
        html.push_str("</option>");
    }
    html.push_str("</select></label>");
}

fn push_submit(html: &mut String, label: &str) {
    html.push_str("<button type=\"submit\">");
    push_escaped(html, label);
    html.push_str("</button></form>");
}

fn push_hidden_common(html: &mut String, m: &AdminPageModel<'_>, action: &str, suffix: &str) {
    let zh = matches!(m.locale, DirectoryLocale::Chinese);
    html.push_str("<input type=\"hidden\" name=\"csrf_token\" value=\"");
    push_escaped(html, m.csrf_token);
    html.push_str("\"><input type=\"hidden\" name=\"action\" value=\"");
    push_escaped(html, action);
    html.push_str("\"><input type=\"hidden\" name=\"expected_generation\" value=\"");
    html.push_str(&m.policy_generation.to_string());
    html.push_str("\"><label>");
    html.push_str(tr(zh, "幂等操作 ID", "Idempotent operation ID"));
    html.push_str("<input name=\"operation_id\" required value=\"");
    push_escaped(html, &format!("{}-{suffix}", m.suggested_operation_id));
    html.push_str("\" autocomplete=\"off\"></label>");
}

fn push_credential_inputs(html: &mut String, sealed_configured: bool, zh: bool) {
    if sealed_configured {
        html.push_str("<label>");
        html.push_str(tr(
            zh,
            "只写密封凭据材料（AES-256-GCM 入库，永不回显；或留空改填下方 Secret 引用名）",
            "Write-only sealed credential material (AES-256-GCM wrapped, never echoed; or leave blank to use Secret binding)",
        ));
        html.push_str("<input type=\"password\" name=\"sealed_material\" autocomplete=\"new-password\"></label>");
    }
    push_optional_input(
        html,
        "credential_secret",
        tr(
            zh,
            "或既有平台 Secret 引用名 (ACCOUNT_SERVICE_*)",
            "Or pre-provisioned Worker Secret name (ACCOUNT_SERVICE_*)",
        ),
    );
}

fn push_input(html: &mut String, name: &str, label: &str, default_value: &str) {
    html.push_str("<label>");
    push_escaped(html, label);
    html.push_str("<input name=\"");
    push_escaped(html, name);
    html.push_str("\" required value=\"");
    push_escaped(html, default_value);
    html.push_str("\" autocomplete=\"off\"></label>");
}

fn push_optional_input(html: &mut String, name: &str, label: &str) {
    html.push_str("<label>");
    push_escaped(html, label);
    html.push_str("<input name=\"");
    push_escaped(html, name);
    html.push_str("\" value=\"\" autocomplete=\"off\"></label>");
}

fn push_chip(html: &mut String, label: &str, value: &str) {
    html.push_str("<div class=\"chip\"><strong>");
    push_escaped(html, label);
    html.push_str(":</strong> ");
    push_escaped(html, value);
    html.push_str("</div>");
}

fn push_td(html: &mut String, value: &str) {
    html.push_str("<td>");
    push_escaped(html, value);
    html.push_str("</td>");
}

pub(super) fn push_escaped(html: &mut String, value: &str) {
    for ch in value.chars() {
        match ch {
            '&' => html.push_str("&amp;"),
            '<' => html.push_str("&lt;"),
            '>' => html.push_str("&gt;"),
            '"' => html.push_str("&quot;"),
            '\'' => html.push_str("&#39;"),
            _ => html.push(ch),
        }
    }
}
