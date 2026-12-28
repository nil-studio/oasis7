//! Script-free navigation: a selection is a canonical GET, never a shared mutable default.
use super::{DETAIL, DirectoryLocale, DirectorySnapshot, Environment, INDEX, Index, Role, Status};
use crate::account_service::admin_view::push_escaped;

const STYLE: &str = r#"
*{box-sizing:border-box}
body{margin:0;background:#f4f8f6;color:#142823;font:16px/1.55 system-ui,sans-serif}
main{max-width:72rem;margin:auto;padding:clamp(1rem,4vw,3rem)}
h1,h2,p{margin:0 0 .6rem}h1{font-size:1.6rem}h2{font-size:1.15rem}
ul{list-style:none;display:grid;gap:1rem;padding:0;
grid-template-columns:repeat(auto-fit,minmax(min(100%,18rem),1fr))}
li,section{background:white;border:1px solid #cfe0d8;border-radius:.75rem;padding:1rem;
min-width:0;overflow-wrap:anywhere}
section{margin-top:1rem;overflow:auto}
a{color:#075c46;text-underline-offset:.2em;font-weight:600}
a:focus-visible{outline:3px solid #b45309;outline-offset:3px}
strong{background:#fff1dc;color:#7a3100;padding:.15rem .5rem;border-radius:.25rem}
code{display:block;font-size:.92rem;color:#36544e}
details{margin:.75rem 0;border:1px solid #cfe0d8;border-radius:.5rem;padding:.85rem}
summary,button{cursor:pointer;font-weight:650;color:#075c46}
label{display:block;font-weight:550;margin:.75rem 0}
input,select,button{display:block;width:100%;font:inherit;padding:.6rem;border:1px solid #809f94;border-radius:.4rem}
button{background:#075c46;color:white;margin-top:.85rem}
form{max-width:36rem;margin:.5rem auto 0}
table{width:100%;border-collapse:collapse;text-align:left}
th,td{border-bottom:1px solid #cfe0d8;padding:.5rem;vertical-align:top;min-width:7rem}
"#;

pub(super) fn start(zh: bool) -> String {
    let (lang, title) = if zh {
        ("zh-CN", "账号管理")
    } else {
        ("en", "Account administration")
    };
    format!(
        r#"<!doctype html><html lang="{lang}"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>{title}</title><style>{STYLE}</style></head><body><main><h1>{title}</h1>"#
    )
}

pub(super) fn summary(html: &mut String, env: &Environment, role: Role, zh: bool) {
    html.push_str("<h2>");
    if env.id == "production" {
        html.push_str(if zh {
            "<strong>正式环境</strong> "
        } else {
            "<strong>Production</strong> "
        });
    }
    html.push_str("<bdi>");
    push_escaped(html, &env.name);
    html.push_str("</bdi></h2><p><code>");
    push_escaped(html, &env.id);
    html.push_str("</code></p><p>");
    html.push_str(match (role, zh) {
        (Role::Reader, true) => "只读",
        (Role::Reader, false) => "Reader",
        (Role::Maintainer, true) => "维护管理员",
        (Role::Maintainer, false) => "Maintainer",
    });
    html.push_str(if zh {
        " · 服务到期（Unix 秒） "
    } else {
        " · Expires (Unix seconds) "
    });
    html.push_str(&env.expires_at_unix.to_string());
    html.push_str("</p>");
}

impl Index<'_> {
    pub(in crate::account_service) fn render(&self, locale: DirectoryLocale) -> String {
        self.render_gateway(locale, None)
    }
    pub(super) fn render_gateway(
        &self,
        locale: DirectoryLocale,
        registry: Option<&super::lifecycle::Registry>,
    ) -> String {
        let zh = matches!(locale, DirectoryLocale::Chinese);
        let mut html = start(zh);
        let operator = registry.is_some_and(|r| r.scopes(&self.actor, self.now).is_ok());
        if operator {
            html.push_str(r#"<nav><a href="/accounts/admin/environments">"#);
            html.push_str(if zh {
                "环境管理"
            } else {
                "Manage environments"
            });
            html.push_str("</a></nav>");
        }
        if self.entries.is_empty() {
            html.push_str(match (operator, zh) {
                (true, true) => "<p>暂无可访问的账号目录。</p>",
                (true, false) => "<p>No accessible account directories.</p>",
                (false, true) => "<p>暂无可访问的环境。</p>",
                (false, false) => "<p>No accessible environments.</p>",
            });
        } else {
            html.push_str(if zh {
                "<p>选择环境</p>"
            } else {
                "<p>Select an environment</p>"
            });
            html.push_str("<nav><ul>");
            for &(env, role) in &self.entries {
                html.push_str("<li>");
                summary(&mut html, env, role, zh);
                if env.available(self.now) {
                    html.push_str("<a href=\"");
                    html.push_str(DETAIL);
                    html.push_str(&env.id);
                    html.push_str("\">");
                    html.push_str(if zh {
                        "可用 · 查看目录"
                    } else {
                        "Available · View directory"
                    });
                    html.push_str("</a>");
                } else {
                    let (cn, en) = match env.status {
                        Status::Active => ("已过期", "Expired"),
                        Status::Preparing => ("准备中", "Preparing"),
                        Status::Stopping => ("停用中", "Stopping"),
                        Status::Disabled => ("已停用", "Disabled"),
                        Status::Failed => ("不可用", "Unavailable"),
                    };
                    html.push_str(if zh { cn } else { en });
                }
                html.push_str("</li>");
            }
            html.push_str("</ul></nav>");
        }
        html.push_str("</main></body></html>");
        html
    }
}

pub(super) fn detail(
    env: &Environment,
    role: Role,
    snapshot: &DirectorySnapshot,
    locale: DirectoryLocale,
) -> String {
    let zh = matches!(locale, DirectoryLocale::Chinese);
    let mut html = start(zh);
    let back = if zh {
        "切换环境"
    } else {
        "Switch environment"
    };
    html.push_str(&format!(
        "<nav><a href=\"{INDEX}\">{back}</a></nav><section>"
    ));
    summary(&mut html, env, role, zh);
    html.push_str(if zh {
        "可用 · 当前页面只读"
    } else {
        "Available · Read-only view"
    });
    html.push_str("</section>");
    html.push_str(&snapshot.render_readonly_html(locale));
    html.push_str("</main></body></html>");
    html
}
