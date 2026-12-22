//! A short-lived, loopback-only bootstrap origin. It has no access to
//! gameplay handlers. Never expose the capability in HTML, query or logs.
use super::*;
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use std::{net::TcpStream, sync::Arc, time::Instant};
const INDEX:&[u8]=br#"<!doctype html><html lang="zh-CN"><meta charset="utf-8"><title>Oasis7</title><link rel="icon" href="data:,"><main id="status"></main><script type="module" src="/enroll.js"></script></html>"#;

pub(super) fn bind(
    listener: &TcpListener,
    leaf: CertificateDer<'static>,
    private: PrivatePkcs8KeyDer<'static>,
    root: &Path,
    authority: &str,
    config: &str,
    managed: bool,
) -> Result<[u8; 32], String> {
    let mut server =
        ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|e| e.to_string())?
            .with_no_client_auth()
            .with_single_cert(vec![leaf], private.into())
            .map_err(|e| e.to_string())?;
    server.alpn_protocols = vec![b"http/1.1".to_vec()];
    server.send_tls13_tickets = 0;
    let server = Arc::new(server);
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|_| "cannot generate enrollment capability")?;
    let token = hex::encode(bytes);
    let path = root.join("enroll.url");
    // The installation lock excludes another enroller. Rotate an abandoned URL.
    let redirect = root.join("enroll.html");
    for old in [&path, &redirect] {
        match fs::remove_file(old) {
            Ok(()) => (),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(storage(e)),
        }
    }
    publish(&path, format!("https://{authority}/#{token}\n").as_bytes()).map_err(storage)?;
    struct Cleanup<'a>(&'a Path);
    impl Drop for Cleanup<'_> {
        fn drop(&mut self) {
            let _ = fs::remove_file(self.0);
        }
    }
    let _cleanup = Cleanup(&path);
    if managed {
        let page = format!(
            r#"<!doctype html><meta name="referrer" content="no-referrer"><meta http-equiv="refresh" content="0;url=https://{authority}/#{token}">"#
        );
        publish(&redirect, page.as_bytes()).map_err(storage)?;
        println!("ENROLL")
    } else {
        println!("Open the private enrollment URL in {}", path.display())
    }
    let _remove_page = Cleanup(&redirect);
    let deadline = Instant::now() + Duration::from_secs(300);
    while !STOP.load(Ordering::Acquire) && Instant::now() < deadline {
        let stream = match listener.accept() {
            Ok((socket, peer)) if peer.ip().is_loopback() => socket,
            Ok(_) => continue,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(10));
                continue;
            }
            Err(e) => return Err(storage(e)),
        };
        stream
            .set_read_timeout(Some(Duration::from_secs(1)))
            .map_err(storage)?;
        stream
            .set_write_timeout(Some(Duration::from_secs(2)))
            .map_err(storage)?;
        let connection = ServerConnection::new(server.clone()).map_err(|e| e.to_string())?;
        let mut tls = StreamOwned::new(connection, stream);
        match request(&mut tls, authority, &token, config) {
            Ok(Some(owner)) => {
                if STOP.load(Ordering::Acquire) || Instant::now() >= deadline {
                    break;
                }
                publish(&root.join("owner"), &owner).map_err(storage)?;
                // If the response is lost the next startup still uses this exact owner.
                let _ = reply(&mut tls, "200 OK", "text/plain", b"OK");
                return Ok(owner);
            }
            Ok(None) => (),
            Err(_) => {
                let _ = reply(&mut tls, "403 Forbidden", "text/plain", b"Denied");
            }
        }
    }
    Err("local enrollment stopped or expired".into())
}

fn reply(
    stream: &mut StreamOwned<ServerConnection, TcpStream>,
    status: &str,
    kind: &str,
    data: &[u8],
) -> io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nCross-Origin-Resource-Policy: same-origin\r\nContent-Security-Policy: default-src 'none'; script-src 'self'; connect-src 'self'; img-src data:; frame-ancestors 'none'; base-uri 'none'\r\n\r\n",
        data.len()
    )?;
    stream.write_all(data)?;
    stream.conn.send_close_notify();
    stream.flush()?;
    stream.sock.shutdown(std::net::Shutdown::Write)?;
    // A refused cross-origin POST may still have an unread TLS body.
    // Discard a bounded tail to avoid resetting the response on Linux.
    stream
        .sock
        .set_read_timeout(Some(Duration::from_millis(60)))?;
    let _ = stream.sock.read(&mut [0; 4096]);
    Ok(())
}

fn reject() -> io::Error {
    io::Error::other("invalid enrollment request")
}

fn route<'a>(head: &'a str, authority: &str) -> io::Result<&'a str> {
    let mut lines = head.split("\r\n");
    let method = lines.next().ok_or_else(reject)?;
    let mut host = None;
    let mut origin = None;
    let mut kind = None;
    let mut length = None;
    for line in lines {
        let (name, value) = line.split_once(':').ok_or_else(reject)?;
        if name.is_empty() || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-') {
            return Err(reject());
        }
        let field = match name.to_ascii_lowercase().as_str() {
            "host" => &mut host,
            "origin" => &mut origin,
            "content-type" => &mut kind,
            "content-length" => &mut length,
            "transfer-encoding" | "expect" | "upgrade" => return Err(reject()),
            _ => continue,
        };
        if field.replace(value.trim()).is_some() {
            return Err(reject());
        }
    }
    let expected = format!("https://{authority}");
    if host != Some(authority) || origin.is_some_and(|o| o != expected) {
        return Err(reject());
    }
    if method == "POST /local-owner HTTP/1.1"
        && origin == Some(&expected)
        && kind == Some("text/plain")
        && length == Some("129")
    {
        return Ok("/local-owner");
    }
    if length.is_some() || kind.is_some() {
        return Err(reject());
    }
    let path = method
        .strip_prefix("GET ")
        .and_then(|v| v.strip_suffix(" HTTP/1.1"))
        .ok_or_else(reject)?;
    if path == "/local-owner" {
        return Err(reject());
    }
    Ok(path)
}

fn request(
    tls: &mut StreamOwned<ServerConnection, TcpStream>,
    authority: &str,
    token: &str,
    config: &str,
) -> io::Result<Option<[u8; 32]>> {
    let deadline = Instant::now() + Duration::from_secs(4);
    let mut data = [0; 8192];
    let mut size = 0;
    let end = loop {
        if Instant::now() >= deadline {
            return Err(reject());
        }
        let n = tls.read(&mut data[size..])?;
        if n == 0 {
            return Err(reject());
        }
        size += n;
        if let Some(i) = data[..size].windows(4).position(|v| v == b"\r\n\r\n") {
            break i;
        }
    };
    let head = std::str::from_utf8(&data[..end]).map_err(|_| reject())?;
    let js = "text/javascript";
    let (kind, content) = match route(head, authority)? {
        "/" => ("text/html; charset=utf-8", INDEX),
        "/enroll.js" => (js, web!("enroll.js")),
        "/browser_game_identity.js" => (js, IDENTITY),
        "/local_gateway_config.js" => (js, CONFIG),
        "/local-config.json" => ("application/json", config.as_bytes()),
        "/local-owner" => {
            let mut body = [0; 129];
            let received = &data[end + 4..size];
            if received.len() > body.len() {
                return Err(reject());
            }
            body[..received.len()].copy_from_slice(received);
            let mut offset = received.len();
            while offset < body.len() {
                if Instant::now() >= deadline {
                    return Err(reject());
                }
                let n = tls.read(&mut body[offset..])?;
                if n == 0 {
                    return Err(reject());
                }
                offset += n;
            }
            if body[64] != b':' || Sha256::digest(&body[..64]) != Sha256::digest(token.as_bytes()) {
                return Err(reject());
            }
            let mut owner = [0; 32];
            hex::decode_to_slice(&body[65..], &mut owner).map_err(|_| reject())?;
            if ed25519_dalek::VerifyingKey::from_bytes(&owner)
                .map_err(|_| reject())?
                .is_weak()
            {
                return Err(reject());
            }
            return Ok(Some(owner));
        }
        _ => return Err(reject()),
    };
    reply(tls, "200 OK", kind, content)?;
    Ok(None)
}

#[test]
fn only_one_same_origin_post_can_supply_an_owner() {
    let host = "127.0.0.1:4173";
    let req = format!(
        "POST /local-owner HTTP/1.1\r\nHost: {host}\r\nOrigin: https://{host}\r\nContent-Length: 129\r\nContent-Type: text/plain"
    );
    assert_eq!(route(&req, host).unwrap(), "/local-owner");
    for bad in [
        req.replace("https://", "http://"),
        req.replace("POST", "GET"),
        req.replace("129", "128"),
        format!("{req}\r\nHost: {host}"),
        format!("{req}\r\nTransfer-Encoding: chunked"),
        req.replace("Origin:", "Other:"),
    ] {
        assert!(route(&bad, host).is_err());
    }
}
