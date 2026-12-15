//! Stage one request only after the complete negotiated HPACK block.
use super::{
    Field, PaidHeaderSyntax,
    h2_headers::FirstHeaders,
    h2_preface::H2Opening,
    h2_request_target::{AUTHORITY_BYTES, H2PseudoHeaders, H2RequestTarget},
};
use crate::orthogonal_blob_read_http::{
    AuthorityPayloads, BlobRoute, Head,
    head_fields::{AuthorityEvent, FieldScan},
    origin_match::{MAX_ORIGINS, OriginMatch},
};
use std::io;

impl<'io, 'socket> H2Opening<'io, 'socket> {
    /// Credential fragments are provisional until both framing and head
    /// validation succeed. A semantic rejection retains the HPACK state.
    // dark: #8602
    pub(crate) fn first_request_head<'origin>(
        self,
        syntax: &PaidHeaderSyntax,
        expected_authority: &str,
        origins: &'origin [String],
    ) -> io::Result<(FirstHeaders<'io, 'socket>, PaidH2Head<'origin, 'io>)> {
        if origins.len() > MAX_ORIGINS {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut fields = H2HeadFields::new(origins);
        let slot = self.traffic.slot;
        let mut payloads = AuthorityPayloads::default();
        let mut active = None;
        let stream = self.first_headers(syntax, |field| {
            let route = fields.target.provisional_route();
            fields.observe(field, |event| {
                if let Some((method, route)) = route {
                    let data = matches!(route, BlobRoute::Upload | BlobRoute::Presign);
                    payloads.observe(method, &route, event, data, slot, &mut active);
                }
            });
            Ok(())
        })?;
        let staged = fields.finish(expected_authority);
        // Exactly as in H1, retain field-level status for the route handler.
        // A failed head cannot expose even successfully decoded payloads.
        let head = PaidH2Head {
            origin: staged.origin,
            request: staged
                .request
                .map(|(target, head)| (target, head, payloads)),
        };
        Ok((stream, head))
    }
}

const FIELD_NAME_BYTES: usize = b"transfer-encoding".len();

#[derive(Clone, Copy)]
enum Part {
    Start,
    Pseudo,
    Name,
    Value(ValueField),
}

#[derive(Clone, Copy)]
enum ValueField {
    Ordinary,
    Host,
    Te,
}

pub(crate) struct PaidH2Head<'origin, 'slot> {
    pub(crate) request: Result<(H2RequestTarget, Head, AuthorityPayloads<'slot>), u16>,
    pub(crate) origin: Option<&'origin str>,
}

struct StagedH2Head<'origin> {
    pub(crate) request: Result<(H2RequestTarget, Head), u16>,
    pub(crate) origin: Option<&'origin str>,
}

/// Only carries provisional facts. No World or socket write is performed.
// dark: #8602
struct H2HeadFields<'origin> {
    target: H2PseudoHeaders,
    scan: FieldScan,
    origins: &'origin [String],
    origin: Option<&'origin str>,
    matching_origin: Option<OriginMatch<'origin>>,
    origin_error: Option<u16>,
    part: Part,
    name: [u8; FIELD_NAME_BYTES],
    name_length: usize,
    origin_seen: bool,
    host: [u8; AUTHORITY_BYTES],
    host_length: usize,
    host_seen: bool,
    te: [u8; b"trailers".len()],
    te_length: usize,
    te_seen: bool,
    invalid: bool,
    value_seen: bool,
    trailing_space: bool,
}

impl<'origin> H2HeadFields<'origin> {
    fn new(origins: &'origin [String]) -> Self {
        Self {
            target: H2PseudoHeaders::new(),
            scan: FieldScan::new(),
            origins,
            origin: None,
            matching_origin: None,
            origin_error: None,
            part: Part::Start,
            name: [0; FIELD_NAME_BYTES],
            name_length: 0,
            origin_seen: false,
            host: [0; AUTHORITY_BYTES],
            host_length: 0,
            host_seen: false,
            te: [0; b"trailers".len()],
            te_length: 0,
            te_seen: false,
            invalid: false,
            value_seen: false,
            trailing_space: false,
        }
    }

    fn observe(&mut self, field: Field<'_>, mut credentials: impl FnMut(AuthorityEvent)) {
        self.target.observe(field);
        match field {
            Field::Begin(_) => {
                self.part = Part::Start;
                self.name_length = 0;
                self.value_seen = false;
                self.trailing_space = false;
            }
            Field::Name(bytes) => self.observe_name(bytes),
            Field::Value(bytes) => {
                if let Some(first) = bytes.first() {
                    self.invalid |= !self.value_seen && matches!(*first, b' ' | b'\t');
                    self.trailing_space = matches!(bytes.last(), Some(b' ' | b'\t'));
                    self.value_seen = true;
                }
                self.start_value();
                if let Part::Value(kind) = self.part {
                    match kind {
                        ValueField::Host => store(&mut self.host, &mut self.host_length, bytes),
                        ValueField::Te => store(&mut self.te, &mut self.te_length, bytes),
                        ValueField::Ordinary => {}
                    }
                    if let Some(origin) = &mut self.matching_origin {
                        origin.feed(bytes);
                    }
                    for &byte in bytes {
                        if let Some(authority) = self.scan.feed(byte) {
                            credentials(authority);
                        }
                    }
                }
            }
            Field::End => {
                self.invalid |= self.trailing_space;
                self.start_value();
                if let Part::Value(kind) = self.part {
                    if matches!(kind, ValueField::Te) {
                        self.invalid |= self
                            .te
                            .get(..self.te_length)
                            .is_none_or(|value| !value.eq_ignore_ascii_case(b"trailers"));
                    }
                    if let Some(event) = self.scan.end_line() {
                        credentials(event);
                    }
                    if let Some(origin) = self.matching_origin.take() {
                        self.origin = origin.finish();
                        if self.origin.is_none() {
                            self.origin_error.get_or_insert(403);
                        }
                    }
                }
            }
        }
    }

    fn finish(self, expected_authority: &str) -> StagedH2Head<'origin> {
        // As in H1, keep a unique trusted configuration reference for
        // error responses too. Failed or repeated origins never qualify.
        let origin = if self.origin_error.is_none() {
            self.origin
        } else {
            None
        };
        StagedH2Head {
            origin,
            request: self.validate(expected_authority),
        }
    }

    fn validate(mut self, expected_authority: &str) -> Result<(H2RequestTarget, Head), u16> {
        if self.invalid {
            return Err(400);
        }
        if let Some(error) = self.origin_error {
            return Err(error);
        }
        let target = self.target.finish()?;
        let authority = target.authority.as_str().as_bytes();
        if self.host_seen {
            if self
                .host
                .get(..self.host_length)
                .is_none_or(|host| !host.eq_ignore_ascii_case(authority))
            {
                return Err(400);
            }
        } else {
            // The common field grammar expects the canonical host.
            for &byte in b"host:".iter().chain(authority) {
                let _ = self.scan.feed(byte);
            }
            let _ = self.scan.end_line();
        }
        if !authority.eq_ignore_ascii_case(expected_authority.as_bytes()) {
            return Err(421);
        }
        let data = match target.route {
            BlobRoute::Read(_) => false,
            BlobRoute::Presign | BlobRoute::Upload => true,
            BlobRoute::Other
            | BlobRoute::Resume
            | BlobRoute::Intent
            | BlobRoute::Register
            | BlobRoute::Revoke
            | BlobRoute::Authority
            | BlobRoute::View => return Err(404),
        };
        let head = Head {
            method: target.method,
            route: target.route,
            fields: self.scan.finish(data)?,
        };
        Ok((target, head))
    }

    fn observe_name(&mut self, bytes: &[u8]) {
        if matches!(self.part, Part::Start) && !bytes.is_empty() {
            self.part = if bytes[0] == b':' {
                Part::Pseudo
            } else {
                Part::Name
            };
        }
        if !matches!(self.part, Part::Name) {
            return;
        }
        store(&mut self.name, &mut self.name_length, bytes);
        for &byte in bytes {
            let _ = self.scan.feed(byte);
        }
    }

    fn start_value(&mut self) {
        if !matches!(self.part, Part::Name) {
            return;
        }
        let kind = match self.name.get(..self.name_length) {
            Some(b"origin") if self.origin_seen => {
                self.origin_error.get_or_insert(400);
                ValueField::Ordinary
            }
            Some(b"origin") => {
                self.origin_seen = true;
                self.matching_origin = Some(OriginMatch::new(self.origins));
                ValueField::Ordinary
            }
            Some(b"host") => {
                self.invalid |= std::mem::replace(&mut self.host_seen, true);
                ValueField::Host
            }
            Some(b"te") => {
                self.invalid |= std::mem::replace(&mut self.te_seen, true);
                ValueField::Te
            }
            Some(b"connection" | b"keep-alive" | b"proxy-connection" | b"upgrade") => {
                self.invalid = true;
                ValueField::Ordinary
            }
            _ => ValueField::Ordinary,
        };
        self.part = Part::Value(kind);
        let _ = self.scan.feed(b':');
    }
}

fn store(buffer: &mut [u8], length: &mut usize, bytes: &[u8]) {
    if let Some(tail) = buffer.get_mut(*length..) {
        let copied = tail.len().min(bytes.len());
        tail[..copied].copy_from_slice(&bytes[..copied]);
    }
    *length += bytes.len();
}

#[cfg(test)]
mod tests {
    use super::super::hpack_fields::Origin;
    use super::*;

    fn staged(extra: &[(&[u8], &[u8])], expected: &str) -> (Result<(), u16>, bool) {
        let origins = ["https://ui.example".to_owned()];
        let mut fields = H2HeadFields::new(&origins);
        let required: &[(&[u8], &[u8])] = &[
            (b":method", b"POST"),
            (b":scheme", b"https"),
            (b":authority", b"example:443"),
            (b":path", b"/v1/blobs/upload"),
        ];
        for &(name, value) in required.iter().chain(extra) {
            fields.observe(Field::Begin(Origin::Indexed), |_| {});
            for byte in name.chunks(1) {
                fields.observe(Field::Name(byte), |_| {});
            }
            for byte in value.chunks(1) {
                fields.observe(Field::Value(byte), |_| {});
            }
            fields.observe(Field::End, |_| {});
        }
        let head = fields.finish(expected);
        (
            head.request.map(|_| ()),
            head.origin == Some(origins[0].as_str()),
        )
    }

    fn stage(extra: &[(&[u8], &[u8])], expected: &str) -> Result<(), u16> {
        staged(extra, expected).0
    }

    #[test]
    fn retains_only_a_unique_trusted_origin_on_semantic_errors() {
        let origin = (&b"origin"[..], &b"https://ui.example"[..]);
        let expected = "example:443";
        assert_eq!(
            staged(&[origin, (b"te", b"gzip")], expected),
            (Err(400), true)
        );
        assert_eq!(staged(&[origin], "other"), (Err(421), true));
        assert_eq!(staged(&[origin, origin], expected), (Err(400), false));
        assert_eq!(
            staged(&[(b"origin", b"https://other")], expected),
            (Err(403), false)
        );
    }

    #[test]
    fn checks_fragmented_host_origin_and_connection_fields() {
        let expected = "example:443";
        stage(
            &[
                (b"host", b"EXAMPLE:443"),
                (b"te", b"Trailers"),
                (b"origin", b"https://ui.example"),
            ],
            expected,
        )
        .unwrap();
        assert_eq!(stage(&[], "other"), Err(421));
        assert_eq!(stage(&[(b"origin", b"https://other")], expected), Err(403));
        for (name, value) in [
            (&b"host"[..], &b"other"[..]),
            (b"te", b"gzip"),
            (b"connection", b"close"),
            (b"upgrade", b"h2c"),
            (b"transfer-encoding", b"chunked"),
            (b"x-extra", b" a"),
            (b"x-extra", b"a "),
        ] {
            assert_eq!(stage(&[(name, value)], expected), Err(400));
        }
        assert_eq!(
            stage(
                &[(b"host", b"example:443"), (b"host", b"example:443")],
                expected
            ),
            Err(400)
        );
    }
}
