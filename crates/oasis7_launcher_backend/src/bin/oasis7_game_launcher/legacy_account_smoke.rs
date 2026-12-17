use super::hosted_account_identity::{
    HOSTED_ACCOUNT_LOGIN_COMPLETE_ROUTE, HOSTED_ACCOUNT_LOGIN_START_ROUTE,
    HOSTED_ACCOUNT_TEST_LOGIN_ROUTE,
};
use super::hosted_player_session::{
    HOSTED_PLAYER_SESSION_ISSUE_ROUTE, HOSTED_PLAYER_SESSION_REFRESH_ROUTE,
    HOSTED_PLAYER_SESSION_RELEASE_ROUTE,
};
use std::net::IpAddr;

const TOKEN_HEADER: &str = "x-oasis7-legacy-account-smoke";

#[derive(Clone, Copy)]
pub(super) struct LegacyAccountAccess {
    pub(super) qa_enabled: bool,
    pub(super) smoke_token: Option<blake3::Hash>,
}

impl From<bool> for LegacyAccountAccess {
    fn from(qa_enabled: bool) -> Self {
        Self {
            qa_enabled,
            smoke_token: None,
        }
    }
}

pub(super) fn token_for_listener(
    listener: &std::net::TcpListener,
) -> Result<Option<blake3::Hash>, String> {
    const TOKEN_ENV: &str = "OASIS7_HOSTED_LEGACY_ACCOUNT_SMOKE_TOKEN";
    let Some(raw) = std::env::var_os(TOKEN_ENV) else {
        return Ok(None);
    };
    let token = zeroize::Zeroizing::new(
        raw.into_string()
            .map_err(|_| format!("{TOKEN_ENV} must be 64 hex digits"))?,
    );
    if !listener
        .local_addr()
        .map_err(|_| "legacy smoke listener unavailable")?
        .ip()
        .is_loopback()
    {
        return Err("legacy account smoke requires a loopback listener".into());
    }
    token_hash(&token)
        .map(Some)
        .ok_or_else(|| format!("{TOKEN_ENV} must be 64 hex digits"))
}

fn token_hash(token: &str) -> Option<blake3::Hash> {
    (token.len() == 64 && token.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| blake3::hash(token.as_bytes()))
}

pub(super) fn is_account_route(path: &str) -> bool {
    path.starts_with("/api/public/hosted-account/")
        || matches!(
            path,
            HOSTED_PLAYER_SESSION_REFRESH_ROUTE
                | HOSTED_PLAYER_SESSION_ISSUE_ROUTE
                | HOSTED_PLAYER_SESSION_RELEASE_ROUTE
        )
}

pub(super) fn is_smoke_route(path: &str) -> bool {
    matches!(
        path,
        HOSTED_ACCOUNT_LOGIN_START_ROUTE
            | HOSTED_ACCOUNT_LOGIN_COMPLETE_ROUTE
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

pub(super) fn authorize(token: &blake3::Hash, peer: IpAddr, request: &str) -> bool {
    if !peer.is_loopback() {
        return false;
    }
    let mut found = None;
    for line in request.lines().skip(1).take_while(|line| !line.is_empty()) {
        let Some((name, value)) = line.split_once(':') else {
            return false;
        };
        let name = name.trim().to_ascii_lowercase();
        if name == "origin" || forwarded_header(&name) {
            return false;
        }
        if name == TOKEN_HEADER {
            if found.is_some() {
                return false;
            }
            let Some(hash) = token_hash(value.trim()) else {
                return false;
            };
            found = Some(hash);
        }
    }
    found.as_ref() == Some(token)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smoke_requires_exact_secret_and_direct_loopback_without_forwarding() {
        let secret = "8e".repeat(32);
        let hash = token_hash(&secret).unwrap();
        let local = "127.0.0.1".parse().unwrap();
        let request = |headers: &str| format!("POST /login HTTP/1.1\r\n{headers}\r\n");
        let header = format!("{TOKEN_HEADER}: {secret}\r\n");
        assert!(authorize(&hash, local, &request(&header)));
        for extra in [
            header.as_str(),
            "Origin: https://player.example\r\n",
            "Forwarded: for=203.0.113.1\r\n",
            "X-Forwarded-Host: player.example\r\n",
        ] {
            assert!(!authorize(
                &hash,
                local,
                &request(&format!("{header}{extra}"))
            ));
        }
        assert!(!authorize(&hash, local, &request("")));
        assert!(!authorize(
            &hash,
            local,
            &request(&format!("{TOKEN_HEADER}: {}\r\n", "ee".repeat(32)))
        ));
        assert!(!authorize(
            &hash,
            "192.0.2.1".parse().unwrap(),
            &request(&header)
        ));
    }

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
