//! Native header field grammar with ranges into the admitted wire.
use super::Result;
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
}
impl<'a> HeadFields<'a> {
    pub(crate) fn get(&self, name: &str) -> Option<&&'a str> {
        let index = NAMES.iter().position(|known| *known == name)?;
        self.values[index].as_ref()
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
    duplicates: u16,
    invalid: bool,
}

enum FieldLine {
    Name {
        candidates: u16,
        len: usize,
    },
    Value {
        slot: Option<usize>,
        start: u16,
        strip_space: bool,
    },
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
                self.line = FieldLine::Value {
                    slot,
                    start: at + 1,
                    strip_space: false,
                };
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
            FieldLine::Value {
                start, strip_space, ..
            } if (32..=126).contains(&byte) => {
                if at == *start {
                    *strip_space = byte == b' ';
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
            FieldLine::Value {
                slot: Some(slot),
                start,
                strip_space,
            } => {
                if self.values[slot].is_some() {
                    self.duplicates |= 1 << slot;
                } else {
                    self.values[slot] = Some(start + u16::from(strip_space)..end);
                }
            }
            FieldLine::Name { len, .. } => {
                // The framer stops at the first empty header line.
                self.invalid = len != 0;
            }
            FieldLine::Value { slot: None, .. } => {}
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
        let fields = HeadFields { values };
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
