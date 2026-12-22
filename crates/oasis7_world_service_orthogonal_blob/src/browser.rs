//! Borrow only assets that the installation prepared before accepting sockets.
//! Request paths are never interpreted as filenames. Both ALPN carriers reuse
//! the admitted connection, bounded TLS records and the original deadline.
use crate::orthogonal_blob_read_http::{BlobMethod, Head};
use std::io::{self, Write};

const MAX_ASSETS: usize = 64;
pub(crate) const MAX_BYTES: usize = 16 * 1024 * 1024;
pub(crate) type Assets<'a> = &'a [(&'a str, &'a [u8])];

pub(crate) fn media_type(path: &[u8]) -> Option<&'static str> {
    if path == b"/" {
        return Some("text/html; charset=utf-8");
    }
    let file = path
        .strip_prefix(b"/browser-game-client/")
        .or_else(|| path.strip_prefix(b"/"))?;
    let dot = file.iter().position(|&b| b == b'.')?;
    if dot == 0
        || !file[..dot]
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(b))
    {
        return None;
    }
    match &file[dot..] {
        b".js" => Some("text/javascript; charset=utf-8"),
        b".css" => Some("text/css; charset=utf-8"),
        b".json" => Some("application/json"),
        b".wasm" => Some("application/wasm"),
        _ => None,
    }
}

pub(crate) fn validate(assets: Assets<'_>) -> Result<(), u16> {
    if assets.is_empty() {
        return Ok(());
    }
    if assets.len() > MAX_ASSETS || !assets.iter().any(|(path, _)| *path == "/") {
        return Err(400);
    }
    for (index, (path, bytes)) in assets.iter().enumerate() {
        if bytes.is_empty()
            || bytes.len() > MAX_BYTES
            || crate::orthogonal_blob_read_http::BrowserPath::parse(path.as_bytes()).is_none()
            || assets[..index].iter().any(|(other, _)| other == path)
        {
            return Err(400);
        }
    }
    Ok(())
}

pub(crate) struct Asset<'a> {
    pub(crate) mime: &'static str,
    pub(crate) body: &'a [u8],
}

pub(crate) fn get<'a>(
    assets: Assets<'a>,
    path: &[u8],
    head: &Head,
    origin: Option<&str>,
) -> Result<Asset<'a>, u16> {
    let (_, body) = assets
        .iter()
        .find(|(name, _)| name.as_bytes() == path)
        .ok_or(404_u16)?;
    if head.method != BlobMethod::Get {
        return Err(405);
    }
    if !head.fields.content_length_is_zero_or_missing()
        || head.fields.has_upload_token()
        || head.fields.has_certificate
        || head.fields.has_signed_request
    {
        return Err(400);
    }
    if let Some(origin) = origin
        && !origin
            .strip_prefix("https://")
            .is_some_and(|authority| head.fields.host_matches(authority))
    {
        return Err(403);
    }
    Ok(Asset {
        mime: media_type(path).ok_or(404_u16)?,
        body,
    })
}

pub(crate) const POLICY: &[(&str, &str)] = &[
    ("cache-control", "no-store"),
    (
        "content-security-policy",
        "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; img-src 'self' data:; object-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'",
    ),
    ("x-content-type-options", "nosniff"),
    ("referrer-policy", "no-referrer"),
    ("cross-origin-resource-policy", "same-origin"),
    ("cross-origin-opener-policy", "same-origin"),
];

impl Asset<'_> {
    pub(crate) fn send_h1(&self, output: &mut impl Write) -> io::Result<()> {
        write!(
            output,
            "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n",
            self.mime,
            self.body.len()
        )?;
        for (name, value) in POLICY {
            write!(output, "{name}: {value}\r\n")?;
        }
        output.write_all(b"\r\n")?;
        output.write_all(self.body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn installation_requires_unambiguous_bounded_routes() {
        assert!(validate(&[]).is_ok());
        assert!(
            validate(&[
                ("/", b"page"),
                ("/a.js", b"js"),
                ("/browser-game-client/wasm_bg.wasm", b"binary")
            ])
            .is_ok()
        );
        for path in [
            "/",
            "/..",
            "/a.js?x",
            "/%2fa.js",
            "/a.js.js",
            "/dir/a.js",
            "/v1/intents",
            "/v1/a.js",
            "/browser-game-client/../x.js",
            "/.css",
            "/a.png",
            "/a.js#fragment",
            "//a.js",
        ] {
            assert!(
                validate(&[("/", b"page"), (path, b"data")]).is_err(),
                "{path}"
            );
        }
        assert!(validate(&[("/a.js", b"data")]).is_err());
        assert!(validate(&[("/", b"")]).is_err());
        assert!(
            validate(&[
                ("/", b"page"),
                (&format!("/{}.js", "a".repeat(71)), b"data")
            ])
            .is_err()
        );
        assert!(validate(&[("/", &vec![0; MAX_BYTES + 1])]).is_err());
    }
}
