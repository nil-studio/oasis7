//! DNS under the admitted exchange's original deadline. No getaddrinfo worker
//! or detached blocking thread survives a timeout; the private current-thread
//! runtime owns and drops all resolver futures before returning.
use super::metered_io::remaining;
use hickory_resolver::{
    TokioResolver,
    config::{LookupIpStrategy, ResolveHosts, ResolverConfig},
};
use std::{
    net::SocketAddr,
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Clone)]
pub enum Target {
    Socket(SocketAddr),
    Name {
        host: String,
        port: u16,
        config: Arc<ResolverConfig>,
    },
}
impl Target {
    pub fn resolve(
        &self,
        deadline: Instant,
        request_timeout: Duration,
    ) -> Result<SocketAddr, String> {
        match self {
            Self::Socket(address) => Ok(*address),
            Self::Name { host, port, config } => resolve_configured(
                host,
                *port,
                deadline,
                request_timeout,
                config.as_ref().clone(),
            ),
        }
    }
}
impl From<SocketAddr> for Target {
    fn from(address: SocketAddr) -> Self {
        Self::Socket(address)
    }
}

/// Local configuration preparation, not a bounded network attempt. The factory
/// must perform this before admitting network work; no system config file is
/// read by the resolver while an exchange is active.
pub fn capture_system_config() -> Result<Arc<ResolverConfig>, String> {
    let (config, _) =
        hickory_resolver::system_conf::read_system_conf().map_err(|e| e.to_string())?;
    if config.name_servers.is_empty()
        || config.name_servers.len() > 8
        || config
            .name_servers
            .iter()
            .any(|server| server.connections.is_empty() || server.connections.len() > 2)
    {
        return Err("system DNS configuration exceeds supported bound".into());
    }
    Ok(Arc::new(ResolverConfig::from_name_servers(
        config.name_servers,
    )))
}

fn resolve_configured(
    host: &str,
    port: u16,
    deadline: Instant,
    request_timeout: Duration,
    config: ResolverConfig,
) -> Result<SocketAddr, String> {
    if host.is_empty() || host.len() > 253 || !host.is_ascii() || port == 0 {
        return Err("invalid controlled DNS name".into());
    }
    remaining(deadline, request_timeout)?;
    let dns_deadline = deadline.min(
        Instant::now()
            .checked_add(request_timeout)
            .ok_or("DNS deadline overflow")?,
    );
    if tokio::runtime::Handle::try_current().is_ok() {
        return Err("controlled synchronous DNS requires its dedicated worker thread".into());
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let result = runtime.block_on(async {
        let mut builder = TokioResolver::builder_with_config(config, Default::default());
        let options = builder.options_mut();
        options.timeout = remaining(dns_deadline, request_timeout)?;
        options.attempts = 1;
        options.ip_strategy = LookupIpStrategy::Ipv4thenIpv6;
        options.num_concurrent_reqs = 1;
        options.max_active_requests = 1;
        options.cache_size = 0;
        options.use_hosts_file = ResolveHosts::Never;
        options.try_tcp_on_error = false;
        let resolver = builder.build().map_err(|e| e.to_string())?;
        // Fully-qualified lookup prevents search-domain expansion. TLS keeps
        // verifying the original configured hostname, never this answer's IP.
        let fqdn = format!("{}.", host.trim_end_matches('.'));
        let answer = tokio::time::timeout_at(
            tokio::time::Instant::from_std(dns_deadline),
            resolver.lookup_ip(fqdn),
        )
        .await
        .map_err(|_| "controlled DNS deadline expired".to_string())?
        .map_err(|e| format!("controlled DNS lookup failed: {e}"))?;
        let mut addresses = answer.iter();
        let first = addresses
            .next()
            .ok_or("controlled DNS returned no address")?;
        if addresses.take(16).count() >= 16 {
            return Err("controlled DNS address set exceeds bound".into());
        }
        remaining(dns_deadline, request_timeout)?;
        Ok(SocketAddr::new(first, port))
    });
    drop(runtime);
    remaining(dns_deadline, request_timeout)?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use hickory_resolver::config::{ConnectionConfig, NameServerConfig};
    use std::net::UdpSocket;

    // Use an ordinary DNS name with the local-only resolver below. The .invalid
    // special-use suffix is rejected locally by Hickory without sending a query.
    fn local_config(address: SocketAddr) -> ResolverConfig {
        let mut connection = ConnectionConfig::udp();
        connection.port = address.port();
        ResolverConfig::from_name_servers(vec![NameServerConfig::new(
            address.ip(),
            true,
            vec![connection],
        )])
    }

    fn silent_dns_attempt(budget: Duration, wall_bound: Duration) -> (String, Duration, usize) {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let config = local_config(socket.local_addr().unwrap());
        let start = Instant::now();
        let error = resolve_configured(
            "budget.example.com",
            443,
            start + budget,
            Duration::from_secs(2),
            config,
        )
        .unwrap_err();
        let elapsed = start.elapsed();
        assert!(
            elapsed < wall_bound,
            "DNS exceeded {wall_bound:?}: {elapsed:?}, {error}"
        );
        socket.set_nonblocking(true).unwrap();
        let mut packet = [0; 4096];
        let mut count = 0;
        loop {
            match socket.recv_from(&mut packet) {
                Ok(_) => count += 1,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(error) => panic!("failed to observe DNS queries: {error}"),
            }
        }
        socket.set_nonblocking(false).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_millis(150)))
            .unwrap();
        let late = socket.recv_from(&mut packet).unwrap_err();
        assert!(matches!(
            late.kind(),
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
        ));
        (error, elapsed, count)
    }

    #[test]
    fn silent_dns_stops_at_original_deadline_without_late_queries() {
        let budget = Duration::from_millis(100);
        let (error, elapsed, count) = silent_dns_attempt(budget, Duration::from_secs(1));
        // The admitted deadline includes runtime setup and scheduling. If it
        // expires before the first send, zero traffic is the correct outcome.
        // Require both the production expiry error and elapsed deadline in that
        // case; the separate in-flight test below still requires real traffic.
        if count == 0 {
            assert_eq!(error, "attempt_expired");
            assert!(elapsed >= budget);
        }
    }

    #[test]
    fn silent_dns_in_flight_stops_without_late_queries() {
        // A separate on-wire fixture gives startup more scheduling room, while
        // keeping the admitted deadline shorter than the per-request timeout.
        let (error, elapsed, count) =
            silent_dns_attempt(Duration::from_secs(1), Duration::from_secs(2));
        assert!(count > 0, "DNS never sent a query: {error}, {elapsed:?}");
        assert!(
            elapsed >= Duration::from_millis(800),
            "silent DNS returned prematurely: {error}, {elapsed:?}"
        );
    }

    #[test]
    fn already_expired_dns_never_sends_a_query() {
        let (error, _, count) = silent_dns_attempt(Duration::ZERO, Duration::from_secs(1));
        assert_eq!(error, "attempt_expired");
        assert_eq!(count, 0);
    }

    #[test]
    fn real_dns_answer_preserves_configured_service_port() {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let config = local_config(socket.local_addr().unwrap());
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let worker = std::thread::spawn(move || {
            let mut packet = [0; 4096];
            let (n, peer) = socket.recv_from(&mut packet).unwrap();
            assert!(n >= 17);
            let mut end = 12;
            while packet[end] != 0 {
                end += 1 + packet[end] as usize;
                assert!(end < n);
            }
            end += 5;
            assert!(end <= n);
            let kind = u16::from_be_bytes([packet[end - 4], packet[end - 3]]);
            assert!(matches!(kind, 1 | 28));
            let mut response = packet[..end].to_vec();
            response[2..4].copy_from_slice(&[0x81, 0x80]);
            response[4..12].copy_from_slice(&[0, 1, 0, 1, 0, 0, 0, 0]);
            response.extend_from_slice(&[0xc0, 0x0c]);
            response.extend_from_slice(&kind.to_be_bytes());
            response.extend_from_slice(&[0, 1, 0, 0, 0, 1]);
            if kind == 1 {
                response.extend_from_slice(&[0, 4, 127, 0, 0, 1]);
            } else {
                response.extend_from_slice(&[0, 16]);
                response.extend_from_slice(&std::net::Ipv6Addr::LOCALHOST.octets());
            }
            socket.send_to(&response, peer).unwrap();
        });
        let result = resolve_configured(
            "budget.example.com",
            8443,
            Instant::now() + Duration::from_secs(2),
            Duration::from_secs(1),
            config,
        )
        .unwrap();
        assert!(result.ip().is_loopback());
        assert_eq!(result.port(), 8443);
        worker.join().unwrap();
    }
}
