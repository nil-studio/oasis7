//! Native header field grammar with ranges into the admitted wire.
use super::{
    Result,
    compact_fields::{AllowedHeaderLists, ContentLength, HeaderList, RequestedHeaders},
};
use std::ops::Range;

pub(super) const NAMES: [&str; 11] = [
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

pub(crate) struct HeadFields<'a> {
    values: [Option<&'a str>; NAMES.len()],
    content_length: Option<Result<u64>>,
    requested_headers: Option<AllowedHeaderLists>,
}
impl<'a> HeadFields<'a> {
    pub(crate) fn get(&self, name: &str) -> Option<&&'a str> {
        let index = NAMES.iter().position(|known| *known == name)?;
        self.values[index].as_ref()
    }
    pub(crate) fn content_length(&self) -> Result<u64> {
        self.content_length.ok_or(411_u16)?
    }

    pub(crate) fn content_length_is_zero_or_missing(&self) -> bool {
        self.content_length.is_none_or(|value| value == Ok(0))
    }

    pub(crate) fn allows_requested_headers(&self, scope: HeaderList) -> bool {
        self.requested_headers.is_none_or(|list| list.allows(scope))
    }

    pub(crate) fn contains_key(&self, name: &str) -> bool {
        self.get(name).is_some()
    }
}

/// Field errors stay provisional until framing, Origin and the route have
/// been accepted. The Origin scan continues even when field grammar fails.
pub(super) struct FieldScan {
    line: FieldLine,
    values: [Option<Range<u16>>; NAMES.len()],
    content_length: Option<Result<u64>>,
    requested_headers: Option<AllowedHeaderLists>,
    seen: u16,
    duplicates: u16,
    invalid: bool,
}

enum FieldLine {
    Name { candidates: u16, len: usize },
    Value { value: FieldValue, first: bool },
}

enum FieldValue {
    Span { slot: usize, start: u16 },
    Length(ContentLength),
    RequestedHeaders(RequestedHeaders),
    Ignored,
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
            values: Default::default(),
            content_length: None,
            requested_headers: None,
            seen: 0,
            duplicates: 0,
            invalid: false,
        }
    }

    pub(super) fn feed(&mut self, byte: u8, at: u16) {
        if self.invalid {
            return;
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
                        "content-length" => FieldValue::Length(ContentLength::new()),
                        "access-control-request-headers" => {
                            FieldValue::RequestedHeaders(RequestedHeaders::new())
                        }
                        _ => FieldValue::Span {
                            slot,
                            start: at + 1,
                        },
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
                    if let FieldValue::Span { start, .. } = value {
                        *start += 1;
                    }
                    return;
                }
                match value {
                    FieldValue::Length(length) => length.feed(byte),
                    FieldValue::RequestedHeaders(list) => list.feed(char::from(byte)),
                    FieldValue::Span { .. } | FieldValue::Ignored => {}
                }
            }
            _ => self.invalid = true,
        }
    }

    pub(super) fn end_line(&mut self, end: u16) {
        if self.invalid {
            return;
        }
        match std::mem::replace(&mut self.line, FieldLine::new()) {
            FieldLine::Value { value, .. } => match value {
                FieldValue::Span { slot, start } => self.values[slot] = Some(start..end),
                FieldValue::Length(length) => self.content_length = Some(length.finish()),
                FieldValue::RequestedHeaders(list) => self.requested_headers = Some(list.finish()),
                FieldValue::Ignored => {}
            },
            FieldLine::Name { len, .. } => {
                // The framer stops at the first empty header line.
                self.invalid = len != 0;
            }
        }
    }

    pub(super) fn finish<'a>(&self, bytes: &'a [u8], data: bool) -> Result<HeadFields<'a>> {
        let ignored = if data { 0 } else { 1 << CONTENT_TYPE };
        if self.invalid || self.duplicates & !ignored != 0 {
            return Err(400);
        }
        let mut values = [None; NAMES.len()];
        for (slot, range) in self.values.iter().enumerate() {
            if let Some(range) = range
                && ignored & (1 << slot) == 0
            {
                let value = bytes
                    .get(usize::from(range.start)..usize::from(range.end))
                    .ok_or(400_u16)?;
                values[slot] = Some(std::str::from_utf8(value).map_err(|_| 400_u16)?);
            }
        }
        let fields = HeadFields {
            values,
            content_length: self.content_length,
            requested_headers: self.requested_headers,
        };
        if fields.get("host").is_none_or(|v| v.is_empty())
            || fields.contains_key("transfer-encoding")
            || fields
                .get("content-encoding")
                .is_some_and(|v| *v != "identity")
        {
            return Err(400);
        }
        Ok(fields)
    }
}
