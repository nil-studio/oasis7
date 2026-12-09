//! Request-line, CORS and field decisions over framed Native HTTP header chunks.

use super::{
    Head, Result,
    head_fields::FieldScan,
    header_framing::{HEADER_LIMIT, HeaderFraming, HeaderProgress},
    origin_match::OriginMatch,
    request_line::{BlobMethod, BlobRoute, RequestLine},
};

const _: () = assert!(HEADER_LIMIT < u16::MAX as usize);

enum Line<'o> {
    Request(RequestLine),
    Header(OriginHeader<'o>),
}

pub(crate) struct HeadScan<'o> {
    framing: HeaderFraming,
    line: Line<'o>,
    pending_cr: bool,
    offset: u16,
    fields: FieldScan,
    origins: &'o [String],
    request: Result<(BlobMethod, BlobRoute)>,
    origin: Result<Option<&'o str>>,
}

impl<'o> HeadScan<'o> {
    pub(crate) fn new(origins: &'o [String]) -> Self {
        Self {
            framing: HeaderFraming::new(),
            line: Line::Request(RequestLine::new()),
            pending_cr: false,
            offset: 0,
            fields: FieldScan::new(),
            origins,
            request: Err(400),
            origin: Ok(None),
        }
    }

    /// Consumes only the framed prefix. Decisions remain provisional until
    /// the completed header has passed the whole UTF-8 check.
    pub(crate) fn feed(&mut self, chunk: &[u8]) -> (usize, HeaderProgress) {
        let (consumed, progress) = self.framing.feed(chunk);
        for &byte in &chunk[..consumed] {
            let at = self.offset;
            self.offset += 1;
            if std::mem::take(&mut self.pending_cr) {
                if byte == b'\n' {
                    self.end_line(at - 1);
                    continue;
                }
                self.feed_byte(b'\r', at - 1);
            }
            if byte == b'\r' {
                self.pending_cr = true;
            } else {
                self.feed_byte(byte, at);
            }
        }
        (consumed, progress)
    }

    pub(super) fn finish<'a>(
        &'a self,
        bytes: &'a [u8],
        data: bool,
        accept_origin: impl FnOnce(Option<&'o str>),
    ) -> Result<Head<'a>> {
        match self.framing.progress() {
            HeaderProgress::Complete => {}
            HeaderProgress::Incomplete | HeaderProgress::InvalidUtf8 => return Err(400),
            HeaderProgress::TooLarge => return Err(413),
        }
        accept_origin(self.origin?);
        let (method, route) = self.request?;
        if !data {
            if !matches!(route, BlobRoute::Read(_)) {
                return Err(404);
            }
            if !matches!(method, BlobMethod::Get | BlobMethod::Options) {
                return Err(405);
            }
        }
        Ok(Head {
            method,
            route,
            fields: self.fields.finish(bytes, data)?,
        })
    }

    fn feed_byte(&mut self, byte: u8, at: u16) {
        match &mut self.line {
            Line::Request(request) => request.feed(&[byte]),
            Line::Header(header) => {
                header.feed(byte, self.origins, &mut self.origin);
                self.fields.feed(byte, at);
            }
        }
    }

    fn end_line(&mut self, end: u16) {
        match std::mem::replace(&mut self.line, Line::Header(OriginHeader::new())) {
            Line::Request(request) => self.request = request.finish(),
            Line::Header(header) => {
                self.fields.end_line(end);
                if let OriginHeader::Value { candidate, .. } = header {
                    self.origin = candidate.finish().map(Some).ok_or(403);
                }
            }
        }
    }
}

enum OriginHeader<'o> {
    Name(OriginName),
    Value {
        candidate: OriginMatch<'o>,
        first: bool,
    },
    Ignored,
}

impl<'o> OriginHeader<'o> {
    fn new() -> Self {
        Self::Name(OriginName::default())
    }

    fn feed(&mut self, byte: u8, origins: &'o [String], origin: &mut Result<Option<&'o str>>) {
        match self {
            Self::Name(_) if origin.is_err() => *self = Self::Ignored,
            Self::Name(name) if byte == b':' => {
                *self = match name.finish() {
                    Some(trimmed) if trimmed || matches!(origin, Ok(Some(_))) => {
                        *origin = Err(400);
                        Self::Ignored
                    }
                    Some(false) => Self::Value {
                        candidate: OriginMatch::new(origins),
                        first: true,
                    },
                    _ => Self::Ignored,
                };
            }
            Self::Name(name) => {
                if !name.feed(byte) {
                    *self = Self::Ignored;
                }
            }
            Self::Value { candidate, first } => {
                if !(std::mem::take(first) && byte == b' ') {
                    candidate.feed(&[byte]);
                }
            }
            Self::Ignored => {}
        }
    }
}

/// Recognizes the legacy Unicode-trimmed name without storing a header name.
/// If trimming made a name into Origin, the Origin pass rejects it.
#[derive(Default)]
struct OriginName {
    matched: usize,
    trimmed: bool,
    scalar: [u8; 4],
    scalar_len: usize,
}

impl OriginName {
    const NAME: &'static [u8] = b"origin";

    fn feed(&mut self, byte: u8) -> bool {
        if self.scalar_len == 0 && byte.is_ascii() {
            return self.feed_char(char::from(byte));
        }
        self.scalar[self.scalar_len] = byte;
        self.scalar_len += 1;
        match std::str::from_utf8(&self.scalar[..self.scalar_len]) {
            Ok(text) => {
                let character = text.chars().next().expect("one complete scalar");
                self.scalar_len = 0;
                self.feed_char(character)
            }
            Err(error) => error.error_len().is_none(),
        }
    }

    fn feed_char(&mut self, value: char) -> bool {
        if value.is_whitespace() {
            self.trimmed = true;
            return self.matched == 0 || self.matched == Self::NAME.len();
        }
        if !value.is_ascii()
            || Self::NAME
                .get(self.matched)
                .is_none_or(|expected| !expected.eq_ignore_ascii_case(&(value as u8)))
        {
            return false;
        }
        self.matched += 1;
        true
    }

    fn finish(&self) -> Option<bool> {
        (self.scalar_len == 0 && self.matched == Self::NAME.len()).then_some(self.trimmed)
    }
}
