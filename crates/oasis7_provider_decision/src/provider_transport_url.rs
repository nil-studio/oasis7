//! Native Host transport URL policy extracted from the original provider.
//!
//! This checks only URL/transport admission; no HTTP request is issued.
//! The shipping provider client delegates admission here and retains its
//! original error mapping, request handling, and capture bounds.
use std::fmt;
use std::net::IpAddr;

use url::Url;

pub const LOOPBACK_HTTP_PROVIDER_TRANSPORT: &str =
    oasis7_client_api::provider::PROVIDER_TRANSPORT_LOOPBACK_HTTP;
pub const REMOTE_HTTPS_PROVIDER_TRANSPORT: &str =
    oasis7_client_api::provider::PROVIDER_TRANSPORT_REMOTE_HTTPS;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderUrlAdmissionError(pub String);

impl fmt::Display for ProviderUrlAdmissionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ProviderUrlAdmissionError {}

fn invalid(reason: impl Into<String>) -> ProviderUrlAdmissionError {
    ProviderUrlAdmissionError(reason.into())
}

pub fn validate_provider_loopback_http_base_url(
    base_url: &str,
) -> Result<Url, ProviderUrlAdmissionError> {
    validate_provider_http_base_url(base_url, LOOPBACK_HTTP_PROVIDER_TRANSPORT)
}

pub fn validate_provider_http_base_url(
    base_url: &str,
    transport: &str,
) -> Result<Url, ProviderUrlAdmissionError> {
    let trimmed = base_url.trim();
    if trimmed.is_empty() {
        return Err(invalid("base url cannot be empty"));
    }
    let url = Url::parse(trimmed).map_err(|error| invalid(error.to_string()))?;
    let Some(host) = url.host_str() else {
        return Err(invalid("host is required"));
    };
    match transport.trim() {
        LOOPBACK_HTTP_PROVIDER_TRANSPORT => {
            if url.scheme() != "http" {
                return Err(invalid("scheme must be http for localhost provider"));
            }
            let bare_host = strip_ipv6_brackets(host.trim());
            if !matches!(bare_host, "127.0.0.1" | "localhost" | "::1") {
                return Err(invalid(
                    "host must be loopback (127.0.0.1 / localhost / ::1)",
                ));
            }
        }
        REMOTE_HTTPS_PROVIDER_TRANSPORT => {
            if url.scheme() != "https" {
                return Err(invalid(
                    "scheme must be https for remote provider transport",
                ));
            }
            if !is_public_remote_https_host(host) {
                return Err(invalid("host must be a public remote https host"));
            }
        }
        _ => {
            return Err(invalid(format!(
                "unsupported provider transport `{transport}`"
            )));
        }
    }
    Ok(url)
}

fn strip_ipv6_brackets(host: &str) -> &str {
    host.strip_prefix('[')
        .and_then(|inner| inner.strip_suffix(']'))
        .unwrap_or(host)
}

fn is_public_ipv4(ipv4: std::net::Ipv4Addr) -> bool {
    let [a, b, c, _] = ipv4.octets();
    let is_special_use = a == 0
        || (a == 100 && (64..=127).contains(&b))
        || (a == 192 && b == 0 && (c == 0 || c == 2))
        || (a == 198 && (b == 18 || b == 19 || (b == 51 && c == 100)))
        || (a == 203 && b == 0 && c == 113)
        || a >= 240;
    !is_special_use
        && !ipv4.is_private()
        && !ipv4.is_loopback()
        && !ipv4.is_link_local()
        && !ipv4.is_unspecified()
        && !ipv4.is_broadcast()
        && !ipv4.is_multicast()
}

fn is_public_remote_https_host(host: &str) -> bool {
    let normalized = strip_ipv6_brackets(host.trim().trim_end_matches('.'));
    if normalized.is_empty()
        || normalized.eq_ignore_ascii_case("localhost")
        || normalized
            .rsplit('.')
            .next()
            .is_some_and(|tld| tld.eq_ignore_ascii_case("localhost"))
        || matches!(normalized, "127.0.0.1" | "::1")
    {
        return false;
    }
    let Ok(ip) = normalized.parse::<IpAddr>() else {
        return true;
    };
    match ip {
        IpAddr::V4(ipv4) => is_public_ipv4(ipv4),
        IpAddr::V6(ipv6) => {
            if let Some(mapped) = ipv6.to_ipv4_mapped() {
                return is_public_ipv4(mapped);
            }
            let segs = ipv6.segments();
            let is_special_use = segs[..6] == [0; 6]
                || segs[..6] == [0x0064, 0xff9b, 0, 0, 0, 0]
                || (segs[0] == 0x2001 && segs[1] == 0x0db8)
                || segs[..4] == [0x0100, 0, 0, 0];
            !is_special_use
                && !ipv6.is_loopback()
                && !ipv6.is_unicast_link_local()
                && !ipv6.is_unique_local()
                && !ipv6.is_unspecified()
                && !ipv6.is_multicast()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_accepts_only_http_and_explicit_loopback_hosts() {
        assert_eq!(
            validate_provider_loopback_http_base_url(" http://127.0.0.1:8000/ ")
                .unwrap()
                .host_str(),
            Some("127.0.0.1"),
        );
        assert!(validate_provider_loopback_http_base_url("http://localhost:8000").is_ok());
        assert_eq!(
            validate_provider_loopback_http_base_url("http://[::1]:8000/")
                .unwrap()
                .host_str(),
            Some("[::1]"),
        );
        for denied in [
            "https://localhost",
            "https://[::1]:8000",
            "http://[::ffff:127.0.0.1]:8000",
            "http://example.com",
            "http://192.168.1.1",
            "",
        ] {
            assert!(
                validate_provider_loopback_http_base_url(denied).is_err(),
                "loopback transport accepted forbidden URL: {denied}",
            );
        }
    }

    #[test]
    fn remote_requires_https_and_rejects_local_private_or_linklocal_hosts() {
        let transport = REMOTE_HTTPS_PROVIDER_TRANSPORT;
        assert!(validate_provider_http_base_url("https://example.com/v1/", transport).is_ok());
        assert!(validate_provider_http_base_url("https://93.184.216.34/v1/", transport).is_ok());
        assert!(
            validate_provider_http_base_url(
                "https://[2606:2800:220:1:248:1893:25c8:1946]/v1/",
                transport,
            )
            .is_ok()
        );
        for denied in [
            "http://example.com",
            "https://localhost",
            "https://localhost.",
            "https://api.localhost",
            "https://127.0.0.1",
            "https://0.0.0.0",
            "https://224.0.0.1",
            "https://255.255.255.255",
            "https://192.168.1.10",
            "https://169.254.1.1",
            "https://[::1]/",
            "https://[::]/",
            "https://[fe80::1]/",
            "https://[fc00::1]/",
            "https://[fd00::1]/",
            "https://[ff02::1]/",
            "https://[::ffff:127.0.0.1]/",
            "https://[::ffff:169.254.169.254]/",
            "https://0.1.2.3/v1/",
            "https://100.64.0.1/v1/",
            "https://100.127.255.254/v1/",
            "https://192.0.0.1/v1/",
            "https://192.0.2.1/v1/",
            "https://198.18.0.1/v1/",
            "https://198.19.255.254/v1/",
            "https://198.51.100.1/v1/",
            "https://203.0.113.1/v1/",
            "https://240.0.0.1/v1/",
            "https://[::127.0.0.1]/",
            "https://[::169.254.169.254]/",
            "https://[64:ff9b::127.0.0.1]/",
            "https://[2001:db8::1]/",
            "https://[100::1]/",
        ] {
            assert!(
                validate_provider_http_base_url(denied, transport).is_err(),
                "remote transport accepted forbidden URL: {denied}",
            );
        }
    }

    #[test]
    fn unknown_transport_and_url_syntax_fail_closed() {
        let err = validate_provider_http_base_url("https://example.com", "unregistered-transport")
            .unwrap_err();
        assert_eq!(
            err.0,
            "unsupported provider transport `unregistered-transport`"
        );
        assert!(
            validate_provider_http_base_url("not a url", REMOTE_HTTPS_PROVIDER_TRANSPORT).is_err()
        );
    }
}
