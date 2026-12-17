use super::hosted_account_identity::{
    HOSTED_ACCOUNT_LOGIN_COMPLETE_ROUTE, HOSTED_ACCOUNT_LOGIN_START_ROUTE,
};
use super::hosted_player_session::{
    HOSTED_PLAYER_SESSION_ISSUE_ROUTE, HOSTED_PLAYER_SESSION_REFRESH_ROUTE,
    HOSTED_PLAYER_SESSION_RELEASE_ROUTE,
};
use std::net::IpAddr;

const TOKEN_HEADER: &str = "x-oasis7-legacy-account-smoke";

#[cfg(not(test))]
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
        if name == "origin" || name == "forwarded" || name.starts_with("x-forwarded-") {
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
}
