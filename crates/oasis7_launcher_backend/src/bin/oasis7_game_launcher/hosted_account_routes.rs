use super::hosted_player_session::{
    HOSTED_PLAYER_SESSION_ISSUE_ROUTE, HOSTED_PLAYER_SESSION_REFRESH_ROUTE,
    HOSTED_PLAYER_SESSION_RELEASE_ROUTE,
};
use std::net::IpAddr;

pub(super) const HOSTED_ACCOUNT_TEST_LOGIN_ROUTE: &str = "/api/public/hosted-account/test-login";

pub(super) fn is_account_route(path: &str) -> bool {
    path.starts_with("/api/public/hosted-account/")
        || matches!(
            path,
            HOSTED_PLAYER_SESSION_REFRESH_ROUTE
                | HOSTED_PLAYER_SESSION_ISSUE_ROUTE
                | HOSTED_PLAYER_SESSION_RELEASE_ROUTE
        )
}

pub(super) fn is_loopback_qa_route(path: &str) -> bool {
    matches!(
        path,
        HOSTED_ACCOUNT_TEST_LOGIN_ROUTE
            | HOSTED_PLAYER_SESSION_REFRESH_ROUTE
            | HOSTED_PLAYER_SESSION_RELEASE_ROUTE
    )
}

fn forwarded_header(name: &str) -> bool {
    matches!(name, "forwarded" | "x-real-ip" | "via") || name.starts_with("x-forwarded-")
}

pub(super) fn qa_request(peer: IpAddr, request: &str) -> bool {
    if !peer.is_loopback() {
        return false;
    }
    let Some(host) = super::hosted_identity::header(request, "host") else {
        return false;
    };
    let Ok(local) = url::Url::parse(&format!("http://{host}/")) else {
        return false;
    };
    if !local
        .host_str()
        .is_some_and(super::static_http::hosted_test_login_allowed_on_host)
        || !local.username().is_empty()
        || local.password().is_some()
        || local.path() != "/"
        || local.query().is_some()
        || local.fragment().is_some()
    {
        return false;
    }
    request
        .lines()
        .skip(1)
        .take_while(|line| !line.is_empty())
        .all(|line| {
            line.split_once(':').is_some_and(|(name, value)| {
                let name = name.trim().to_ascii_lowercase();
                !forwarded_header(&name)
                    && (name != "origin" || value.trim() == format!("http://{host}"))
                    && (name != "sec-fetch-site" || matches!(value.trim(), "none" | "same-origin"))
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn existing_qa_session_path_requires_direct_same_origin_loopback() {
        let local = "127.0.0.1".parse().unwrap();
        let send = |extra: &str| format!("POST / HTTP/1.1\r\nHost: 127.0.0.1:6363\r\n{extra}\r\n");
        assert!(qa_request(
            local,
            &send("Origin: http://127.0.0.1:6363\r\nSec-Fetch-Site: same-origin\r\n")
        ));
        assert!(qa_request(local, &send("")));
        for forbidden in [
            "X-Real-IP: 127.0.0.1",
            "Origin: https://player.example",
            "Sec-Fetch-Site: cross-site",
            "Forwarded: for=127.0.0.1",
        ] {
            assert!(!qa_request(local, &send(&format!("{forbidden}\r\n"))));
        }
        assert!(!qa_request(
            local,
            "GET / HTTP/1.1\r\nHost: player.example\r\n\r\n"
        ));
    }
}
