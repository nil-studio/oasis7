//! Bounded request-target facts from the authenticated H2 header block.
use super::hpack_fields::Field;
use crate::orthogonal_blob_read_http::request_line::{BlobMethod, BlobRoute, MAX_TOKEN_BYTES};
use std::{net::Ipv6Addr, str};

pub(super) const AUTHORITY_BYTES: usize = 255 + 1 + 5;

#[derive(Clone, Copy)]
enum Name {
    Pending,
    Regular,
    Method,
    Path,
    Scheme,
    Authority,
    UnknownPseudo,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct H2RequestTarget {
    pub(crate) method: BlobMethod,
    pub(crate) route: BlobRoute,
    pub(crate) authority: H2RequestAuthority,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct H2RequestAuthority {
    bytes: [u8; AUTHORITY_BYTES],
    length: usize,
}

impl H2RequestAuthority {
    pub(super) fn parse(input: &[u8]) -> Option<Self> {
        let value = str::from_utf8(input).ok()?;
        let port = if let Some(literal) = value.strip_prefix('[') {
            let (address, tail) = literal.split_once(']')?;
            address.parse::<Ipv6Addr>().ok()?;
            if tail.is_empty() {
                None
            } else {
                Some(tail.strip_prefix(':')?)
            }
        } else {
            let (host, port) = value
                .split_once(':')
                .map_or((value, None), |(host, port)| (host, Some(port)));
            if host.is_empty()
                || !host
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b".-_".contains(&byte))
            {
                return None;
            }
            port
        };
        if let Some(port) = port {
            if !port.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            port.parse::<u16>().ok()?;
        }
        let mut bytes = [0; AUTHORITY_BYTES];
        bytes.get_mut(..input.len())?.copy_from_slice(input);
        Some(Self {
            bytes,
            length: input.len(),
        })
    }

    pub(crate) fn as_str(&self) -> &str {
        str::from_utf8(&self.bytes[..self.length]).expect("validated H2 authority")
    }
}

/// Provisional until the authenticated header block and stream admission pass.
// dark: #8602
pub(crate) struct H2PseudoHeaders {
    name: Name,
    name_bytes: [u8; b":authority".len()],
    name_len: usize,
    value: [u8; AUTHORITY_BYTES],
    length: usize,
    regular_seen: bool,
    invalid: bool,
    method: Option<BlobMethod>,
    route: Option<BlobRoute>,
    https: Option<bool>,
    authority: Option<H2RequestAuthority>,
}

impl H2PseudoHeaders {
    pub(crate) fn new() -> Self {
        Self {
            name: Name::Pending,
            name_bytes: [0; b":authority".len()],
            name_len: 0,
            value: [0; AUTHORITY_BYTES],
            length: 0,
            regular_seen: false,
            invalid: false,
            method: None,
            route: None,
            https: None,
            authority: None,
        }
    }

    pub(crate) fn observe(&mut self, field: Field<'_>) {
        match field {
            Field::Begin(_) => {
                self.name = Name::Pending;
                self.name_len = 0;
                self.length = 0;
            }
            Field::Name(bytes) => append(&mut self.name_bytes, &mut self.name_len, bytes),
            Field::Value(bytes) => match self.resolve_name() {
                Name::Method | Name::Path | Name::Scheme | Name::Authority => {
                    append(&mut self.value, &mut self.length, bytes);
                }
                _ => {}
            },
            Field::End => self.finish_field(),
        }
    }

    // Used only to select bounded storage for subsequent regular fields.
    // Pseudo-headers after the first regular field invalidate the whole head.
    pub(super) fn provisional_route(&self) -> Option<(BlobMethod, BlobRoute)> {
        self.method.zip(self.route)
    }

    pub(crate) fn finish(self) -> Result<H2RequestTarget, u16> {
        if self.invalid || self.https != Some(true) {
            return Err(400);
        }
        Ok(H2RequestTarget {
            method: self.method.ok_or(400_u16)?,
            route: self.route.ok_or(400_u16)?,
            authority: self.authority.ok_or(400_u16)?,
        })
    }

    fn resolve_name(&mut self) -> Name {
        if matches!(self.name, Name::Pending) {
            self.name = if self.name_len > 0 && self.name_bytes[0] == b':' {
                self.invalid |= self.regular_seen;
                match self.name_bytes.get(..self.name_len) {
                    Some(b":method") => Name::Method,
                    Some(b":path") => Name::Path,
                    Some(b":scheme") => Name::Scheme,
                    Some(b":authority") => Name::Authority,
                    _ => Name::UnknownPseudo,
                }
            } else {
                self.regular_seen = true;
                Name::Regular
            };
        }
        self.name
    }

    fn finish_field(&mut self) {
        let name = self.resolve_name();
        let bytes = self.value.get(..self.length);
        self.invalid |= match name {
            Name::Method => {
                self.method
                    .replace(BlobMethod::from_token(bytes.unwrap_or_default()))
                    .is_some()
                    || !bytes.is_some_and(|method| {
                        !method.is_empty()
                            && method.len() <= MAX_TOKEN_BYTES
                            && method.iter().all(|byte| {
                                byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(byte)
                            })
                    })
            }
            Name::Path => {
                self.route
                    .replace(BlobRoute::from_token(bytes.unwrap_or_default()))
                    .is_some()
                    || !bytes.is_some_and(|path| {
                        path.starts_with(b"/")
                            && path.iter().all(|b| b.is_ascii_graphic() && *b != b'#')
                    })
            }
            Name::Scheme => self.https.replace(bytes == Some(b"https")).is_some(),
            Name::Authority => match bytes.and_then(H2RequestAuthority::parse) {
                Some(authority) => self.authority.replace(authority).is_some(),
                None => true,
            },
            Name::UnknownPseudo => true,
            Name::Pending | Name::Regular => false,
        };
    }
}

fn append(buffer: &mut [u8], length: &mut usize, bytes: &[u8]) {
    // The H2 header list bound limits the total decoded bytes before this call.
    let end = *length + bytes.len();
    if let Some(destination) = buffer.get_mut(*length..) {
        let copied = destination.len().min(bytes.len());
        destination[..copied].copy_from_slice(&bytes[..copied]);
    }
    *length = end;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orthogonal_blob_read_http::tls13_input::native_owner::hpack_fields::Origin;

    fn field(target: &mut H2PseudoHeaders, name: &[u8], value: &[u8]) {
        target.observe(Field::Begin(Origin::Indexed));
        for fragment in name.chunks(3) {
            target.observe(Field::Name(fragment));
        }
        for fragment in value.chunks(5) {
            target.observe(Field::Value(fragment));
        }
        target.observe(Field::End);
    }

    fn target(scheme: &[u8], authority: &[u8]) -> H2PseudoHeaders {
        let mut target = H2PseudoHeaders::new();
        field(&mut target, b":path", b"/v1/blobs/upload");
        field(&mut target, b":method", b"POST");
        field(&mut target, b":scheme", scheme);
        field(&mut target, b":authority", authority);
        target
    }

    #[test]
    fn verifies_the_fragmented_native_request_target() {
        let mut facts = target(b"https", b"[::1]:8443");
        field(&mut facts, b"content-length", b"0");
        let facts = facts.finish().unwrap();
        assert_eq!(facts.method, BlobMethod::Post);
        assert_eq!(facts.route, BlobRoute::Upload);
        assert_eq!(facts.authority.as_str(), "[::1]:8443");
    }

    #[test]
    fn rejects_duplicate_late_and_unknown_pseudo_headers() {
        let mut duplicate = target(b"https", b"localhost");
        field(&mut duplicate, b":method", b"GET");
        assert_eq!(duplicate.finish(), Err(400));
        let mut late = H2PseudoHeaders::new();
        field(&mut late, b"x-app", b"known");
        field(&mut late, b":method", b"GET");
        field(&mut late, b":scheme", b"https");
        field(&mut late, b":path", b"/v1/blobs/upload");
        field(&mut late, b":authority", b"localhost");
        assert_eq!(late.finish(), Err(400));
        let mut unknown = target(b"https", b"localhost");
        unknown.observe(Field::Begin(Origin::Indexed));
        unknown.observe(Field::Name(b":long-unknown-pseudo"));
        unknown.observe(Field::End);
        assert_eq!(unknown.finish(), Err(400));
        assert_eq!(target(b"http", b"localhost").finish(), Err(400));
        assert_eq!(target(b"https", b"user@localhost").finish(), Err(400));
        assert_eq!(target(b"https", b"[").finish(), Err(400));
        assert_eq!(target(b"https", b"[::1]extra").finish(), Err(400));
        assert_eq!(target(b"https", b"localhost:65536").finish(), Err(400));
    }
}
