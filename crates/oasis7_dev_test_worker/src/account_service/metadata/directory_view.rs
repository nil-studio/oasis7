//! Read-only directory markup: no route, state, or transport.
use super::DirectorySnapshot;

#[derive(Clone, Copy)]
pub(in crate::account_service) enum DirectoryLocale {
    English,
    Chinese,
}

impl DirectoryLocale {
    fn labels(self) -> [&'static str; 12] {
        match self {
            Self::English => [
                "Account directory",
                "Policy version: ",
                "No accounts",
                "Account list (read-only)",
                "Alias",
                "Account reference",
                "Account ID",
                "Provider",
                "Environment",
                "Credential version",
                "Status",
                "Disabled",
            ],
            Self::Chinese => [
                "账号目录",
                "策略版本：",
                "暂无账号",
                "账号清单（只读）",
                "别名",
                "账号引用",
                "账号 ID",
                "提供方",
                "环境",
                "凭据版本",
                "状态",
                "已停用",
            ],
        }
    }

    fn enabled(self) -> &'static str {
        match self {
            Self::English => "Not disabled",
            Self::Chinese => "未停用",
        }
    }
}

pub(super) fn render(snapshot: &DirectorySnapshot, locale: DirectoryLocale) -> String {
    let labels = locale.labels();
    let mut html = String::from("<section><h2>");
    html.push_str(labels[0]);
    html.push_str("</h2><p>");
    html.push_str(labels[1]);
    html.push_str(&snapshot.policy_generation.to_string());
    html.push_str("</p>");
    if snapshot.accounts.is_empty() {
        html.push_str("<p>");
        html.push_str(labels[2]);
        html.push_str("</p></section>");
        return html;
    }
    html.push_str("<table><caption>");
    html.push_str(labels[3]);
    html.push_str("</caption><thead><tr>");
    for label in &labels[4..11] {
        html.push_str("<th scope=\"col\">");
        html.push_str(label);
        html.push_str("</th>");
    }
    html.push_str("</tr></thead><tbody>");
    for account in &snapshot.accounts {
        html.push_str("<tr>");
        cell(&mut html, &account.alias);
        cell(&mut html, &account.account_ref);
        cell(&mut html, &account.account_id);
        cell(&mut html, &account.provider);
        cell(&mut html, &account.environment);
        cell(&mut html, &account.credential_version.to_string());
        cell(
            &mut html,
            if account.disabled {
                labels[11]
            } else {
                locale.enabled()
            },
        );
        html.push_str("</tr>");
    }
    html.push_str("</tbody></table></section>");
    html
}

fn cell(html: &mut String, value: &str) {
    html.push_str("<td>");
    for character in value.chars() {
        match character {
            '&' => html.push_str("&amp;"),
            '<' => html.push_str("&lt;"),
            '>' => html.push_str("&gt;"),
            '"' => html.push_str("&quot;"),
            '\'' => html.push_str("&#39;"),
            _ => html.push(character),
        }
    }
    html.push_str("</td>");
}

#[cfg(test)]
mod tests {
    use super::super::DirectoryEntry;
    use super::*;

    #[test]
    fn renders_only_typed_metadata_in_order_and_as_text() {
        let snapshot = DirectorySnapshot {
            policy_generation: 7,
            accounts: vec![
                DirectoryEntry {
                    account_ref: "a".into(),
                    account_id: "synthetic-a".into(),
                    alias: "研发 <&> \"' Ω".into(),
                    provider: "test".into(),
                    environment: "test".into(),
                    credential_version: 1,
                    disabled: false,
                },
                DirectoryEntry {
                    account_ref: "b".into(),
                    account_id: "synthetic-b".into(),
                    alias: "試験".into(),
                    provider: "example".into(),
                    environment: "test".into(),
                    credential_version: 2,
                    disabled: true,
                },
            ],
        };
        let before = serde_json::to_value(&snapshot).unwrap();
        let html = snapshot.render_readonly_html(DirectoryLocale::Chinese);
        assert!(html.contains("<p>策略版本：7</p>"));
        assert!(html.contains(concat!(
            "<tbody><tr><td>研发 &lt;&amp;&gt; &quot;&#39; Ω</td>",
            "<td>a</td><td>synthetic-a</td><td>test</td><td>test</td><td>1</td><td>未停用</td></tr>",
            "<tr><td>試験</td><td>b</td><td>synthetic-b</td><td>example</td><td>test</td>",
            "<td>2</td><td>已停用</td></tr></tbody>"
        )));
        assert!(!html.contains("研发 <&>"));
        for tag in ["<form", "<input", "<button", "<script", "href=", "src="] {
            assert!(!html.contains(tag));
        }
        let english = snapshot.render_readonly_html(DirectoryLocale::English);
        assert!(english.contains("<h2>Account directory</h2>"));
        assert!(english.contains("<td>Not disabled</td>"));
        assert!(english.contains("<td>Disabled</td>"));
        assert_eq!(serde_json::to_value(&snapshot).unwrap(), before);
    }

    #[test]
    fn empty_directory_does_not_suggest_an_operation() {
        let snapshot = DirectorySnapshot {
            policy_generation: 9,
            accounts: vec![],
        };
        assert_eq!(
            snapshot.render_readonly_html(DirectoryLocale::Chinese),
            "<section><h2>账号目录</h2><p>策略版本：9</p><p>暂无账号</p></section>"
        );
        assert_eq!(
            snapshot.render_readonly_html(DirectoryLocale::English),
            "<section><h2>Account directory</h2><p>Policy version: 9</p><p>No accounts</p></section>"
        );
    }
}
