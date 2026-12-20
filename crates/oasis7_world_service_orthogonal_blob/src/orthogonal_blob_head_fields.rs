//! Native header grammar and typed field results. Authority values stream out as events.
use super::{
    BlobMethod, Result,
    compact_fields::{
        AllowedHeaderLists, ContentLength, HeaderList, RequestedHeaders, UploadToken,
        UploadTokenValue,
    },
};

const TRANSFER_ENCODING: usize = 2;
const SIGNED_REQUEST: usize = 5;
#[cfg(target_os = "linux")]
const CERTIFICATE: usize = 6;
const NAMES: [&str; 11] = [
    "host",
    "content-length",
    "transfer-encoding",
    "content-encoding",
    "origin",
    "x-oasis7-signed-request",
    "x-oasis7-session-certificate",
    "x-oasis7-upload-token",
    "access-control-request-method",
    "access-control-request-headers",
    "content-type",
];
const CONTENT_TYPE: usize = NAMES.len() - 1;

const ENCODING: [&[u8]; 1] = [b"identity"];
const PREFLIGHT_METHODS: [&[u8]; 2] = [b"GET", b"POST"];
const CONTENT_TYPES: [&[u8]; 2] = [b"application/json", b"application/octet-stream"];

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum NativeContentType {
    Json,
    OctetStream,
}

pub(crate) struct HeadFields {
    pub(crate) has_signed_request: bool,
    #[cfg(target_os = "linux")]
    pub(crate) has_certificate: bool,
    facts: FieldFacts,
    content_type: Option<NativeContentType>,
}
impl HeadFields {
    #[cfg(target_os = "linux")]
    pub(crate) fn host_matches(&self, authority: &str) -> bool {
        self.facts
            .host
            .bytes
            .get(..self.facts.host.len)
            .is_some_and(|name| name.eq_ignore_ascii_case(authority.as_bytes()))
    }

    pub(crate) fn content_length(&self) -> Result<u64> {
        self.facts.content_length.ok_or(411_u16)?
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn h2_declared_length(&self) -> Result<Option<u64>> {
        self.facts.content_length.transpose()
    }

    pub(crate) fn content_length_is_zero_or_missing(&self) -> bool {
        self.facts.content_length.is_none_or(|value| value == Ok(0))
    }

    pub(crate) fn allows_requested_headers(&self, scope: HeaderList) -> bool {
        self.facts
            .requested_headers
            .is_none_or(|list| list.allows(scope))
    }

    pub(crate) fn matches_preflight_method(&self, method: BlobMethod) -> bool {
        self.facts.preflight_method == Some(method)
    }

    pub(crate) fn matches_content_type(&self, content_type: NativeContentType) -> bool {
        self.content_type == Some(content_type)
    }

    pub(crate) fn has_upload_token(&self) -> bool {
        self.facts.upload_token.is_some()
    }

    pub(crate) fn upload_token(&self) -> Result<UploadTokenValue> {
        self.facts.upload_token.ok_or(400_u16)?
    }
}

// The native H1 owner compares Host with the configured authority after
// framing. Preserve the plain transport's grammar even for longer values.
#[cfg(target_os = "linux")]
struct Host {
    bytes: [u8; 261],
    trailing_space: bool,
    len: usize,
}

#[cfg(target_os = "linux")]
impl Default for Host {
    fn default() -> Self {
        Self {
            bytes: [0; 261],
            trailing_space: false,
            len: 0,
        }
    }
}

#[derive(Default)]
struct FieldFacts {
    content_length: Option<Result<u64>>,
    requested_headers: Option<AllowedHeaderLists>,
    preflight_method: Option<BlobMethod>,
    content_type: Option<NativeContentType>,
    upload_token: Option<Result<UploadTokenValue>>,
    host_nonempty: bool,
    #[cfg(target_os = "linux")]
    host: Host,
    unsupported_encoding: bool,
}

/// Field errors stay provisional until framing, Origin and the route have
/// been accepted. The Origin scan continues even when field grammar fails.
pub(super) struct FieldScan {
    line: FieldLine,
    facts: FieldFacts,
    seen: u16,
    duplicates: u16,
    invalid: bool,
}

enum FieldLine {
    Name { candidates: u16, len: usize },
    Value { value: FieldValue, first: bool },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum AuthorityField {
    SignedRequest,
    Certificate,
}

pub(crate) enum AuthorityEvent {
    Value(AuthorityField, u8),
    End(AuthorityField),
}

enum FieldValue {
    Authority(AuthorityField),
    Host(bool),
    ContentEncoding(ExactValue),
    Length(ContentLength),
    PreflightMethod(ExactValue),
    RequestedHeaders(RequestedHeaders),
    ContentType(ExactValue),
    UploadToken(UploadToken),
    Ignored,
}

struct ExactValue {
    candidates: u8,
    len: usize,
}

impl ExactValue {
    fn new(expected: &[&[u8]]) -> Self {
        Self {
            candidates: (1 << expected.len()) - 1,
            len: 0,
        }
    }

    fn feed(&mut self, byte: u8, expected: &[&[u8]]) {
        for (slot, literal) in expected.iter().enumerate() {
            if literal.get(self.len) != Some(&byte) {
                self.candidates &= !(1 << slot);
            }
        }
        self.len += 1;
    }

    fn finish(self, expected: &[&[u8]]) -> Option<usize> {
        expected.iter().enumerate().position(|(slot, literal)| {
            self.candidates & (1 << slot) != 0 && literal.len() == self.len
        })
    }
}

impl FieldLine {
    fn new() -> Self {
        Self::Name {
            candidates: (1 << NAMES.len()) - 1,
            len: 0,
        }
    }
}

impl FieldScan {
    pub(super) fn new() -> Self {
        Self {
            line: FieldLine::new(),
            facts: FieldFacts::default(),
            seen: 0,
            duplicates: 0,
            invalid: false,
        }
    }

    pub(super) fn feed(&mut self, byte: u8) -> Option<AuthorityEvent> {
        if self.invalid {
            return None;
        }
        match &mut self.line {
            FieldLine::Name { candidates, len } if byte == b':' && *len != 0 => {
                let slot = (0..NAMES.len())
                    .find(|&slot| *candidates & (1 << slot) != 0 && NAMES[slot].len() == *len);
                let value = if let Some(slot) = slot {
                    let flag = 1 << slot;
                    let repeated = self.seen & flag;
                    self.seen |= flag;
                    self.duplicates |= repeated;
                    match NAMES[slot] {
                        _ if repeated != 0 => FieldValue::Ignored,
                        "host" => FieldValue::Host(false),
                        "content-encoding" => {
                            FieldValue::ContentEncoding(ExactValue::new(&ENCODING))
                        }
                        "content-length" => FieldValue::Length(ContentLength::new()),
                        "access-control-request-method" => {
                            FieldValue::PreflightMethod(ExactValue::new(&PREFLIGHT_METHODS))
                        }
                        "access-control-request-headers" => {
                            FieldValue::RequestedHeaders(RequestedHeaders::new())
                        }
                        "content-type" => FieldValue::ContentType(ExactValue::new(&CONTENT_TYPES)),
                        "x-oasis7-upload-token" => FieldValue::UploadToken(UploadToken::new()),
                        "x-oasis7-signed-request" => {
                            FieldValue::Authority(AuthorityField::SignedRequest)
                        }
                        "x-oasis7-session-certificate" => {
                            FieldValue::Authority(AuthorityField::Certificate)
                        }
                        // Origin is handled by HeadScan, and transfer-encoding
                        // is rejected by presence when finishing the grammar.
                        _ => FieldValue::Ignored,
                    }
                } else {
                    FieldValue::Ignored
                };
                self.line = FieldLine::Value { value, first: true };
            }
            FieldLine::Name { candidates, len }
                if byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte) =>
            {
                let mut pending = *candidates;
                while pending != 0 {
                    let slot = pending.trailing_zeros() as usize;
                    let flag = 1 << slot;
                    if !NAMES[slot]
                        .as_bytes()
                        .get(*len)
                        .is_some_and(|expected| expected.eq_ignore_ascii_case(&byte))
                    {
                        *candidates &= !flag;
                    }
                    pending &= !flag;
                }
                *len += 1;
            }
            FieldLine::Value { value, first } if (32..=126).contains(&byte) => {
                if std::mem::take(first) && byte == b' ' {
                    return None;
                }
                match value {
                    FieldValue::Host(nonempty) => {
                        *nonempty = true;
                        #[cfg(target_os = "linux")]
                        {
                            let host = &mut self.facts.host;
                            // Ignore edge spaces without retaining a potentially
                            // long suffix. A space inside an authority is invalid.
                            if byte == b' ' {
                                host.trailing_space = host.len != 0;
                            } else if host.trailing_space {
                                host.len = host.bytes.len() + 1;
                            } else {
                                if let Some(target) = host.bytes.get_mut(host.len) {
                                    *target = byte;
                                }
                                host.len += 1;
                            }
                        }
                    }
                    FieldValue::ContentEncoding(encoding) => encoding.feed(byte, &ENCODING),
                    FieldValue::Length(length) => length.feed(byte),
                    FieldValue::PreflightMethod(method) => method.feed(byte, &PREFLIGHT_METHODS),
                    FieldValue::RequestedHeaders(list) => list.feed(char::from(byte)),
                    FieldValue::ContentType(kind) => {
                        kind.feed(byte.to_ascii_lowercase(), &CONTENT_TYPES)
                    }
                    FieldValue::UploadToken(token) => token.feed(byte),
                    FieldValue::Authority(field) => {
                        return Some(AuthorityEvent::Value(*field, byte));
                    }
                    FieldValue::Ignored => {}
                }
            }
            _ => self.invalid = true,
        }
        None
    }

    pub(super) fn end_line(&mut self) -> Option<AuthorityEvent> {
        if self.invalid {
            return None;
        }
        match std::mem::replace(&mut self.line, FieldLine::new()) {
            FieldLine::Value { value, .. } => match value {
                FieldValue::Authority(field) => return Some(AuthorityEvent::End(field)),
                FieldValue::Host(nonempty) => self.facts.host_nonempty = nonempty,
                FieldValue::ContentEncoding(encoding) => {
                    self.facts.unsupported_encoding = encoding.finish(&ENCODING).is_none();
                }
                FieldValue::Length(length) => self.facts.content_length = Some(length.finish()),
                FieldValue::PreflightMethod(method) => {
                    self.facts.preflight_method = method
                        .finish(&PREFLIGHT_METHODS)
                        .map(|index| [BlobMethod::Get, BlobMethod::Post][index]);
                }
                FieldValue::RequestedHeaders(list) => {
                    self.facts.requested_headers = Some(list.finish());
                }
                FieldValue::ContentType(kind) => {
                    self.facts.content_type = kind.finish(&CONTENT_TYPES).map(|index| {
                        [NativeContentType::Json, NativeContentType::OctetStream][index]
                    });
                }
                FieldValue::UploadToken(token) => self.facts.upload_token = Some(token.finish()),
                FieldValue::Ignored => {}
            },
            FieldLine::Name { len, .. } => {
                // The framer stops at the first empty header line.
                self.invalid = len != 0;
            }
        }
        None
    }

    pub(super) fn finish(self, data: bool) -> Result<HeadFields> {
        let ignored = if data { 0 } else { 1 << CONTENT_TYPE };
        if self.invalid
            || self.duplicates & !ignored != 0
            || !self.facts.host_nonempty
            || self.seen & (1 << TRANSFER_ENCODING) != 0
            || self.facts.unsupported_encoding
        {
            return Err(400);
        }
        Ok(HeadFields {
            has_signed_request: self.seen & (1 << SIGNED_REQUEST) != 0,
            #[cfg(target_os = "linux")]
            has_certificate: self.seen & (1 << CERTIFICATE) != 0,
            content_type: if data { self.facts.content_type } else { None },
            facts: self.facts,
        })
    }
}
