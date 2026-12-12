//! Allocation-free field state used by the whole and fragmented HTTP head.
//! These are DATA validators, never origin/World authorization capabilities.
use super::head_hex::HexField;
use std::convert::Infallible;

#[derive(Clone, Copy)]
pub(crate) enum HeaderList {
    Get,
    Presign,
    Upload,
}
const SIGNED: &str = "x-oasis7-signed-request";
const CERTIFICATE: &str = "x-oasis7-session-certificate";
const CONTENT_TYPE: &str = "content-type";
const TOKEN: &str = "x-oasis7-upload-token";
const REQUEST_FIELDS: [&str; 4] = [SIGNED, CERTIFICATE, CONTENT_TYPE, TOKEN];

pub(crate) struct RequestedHeaders {
    candidates: u8,
    position: usize,
    leading: bool,
    trailing: bool,
    allowed: [bool; 3],
}
impl RequestedHeaders {
    pub(crate) fn new() -> Self {
        Self {
            candidates: 15,
            position: 0,
            leading: true,
            trailing: false,
            allowed: [true; 3],
        }
    }
    pub(crate) fn feed(&mut self, value: char) {
        if value == ',' {
            self.end_token();
            return;
        }
        if value.is_whitespace() {
            if !self.leading {
                self.trailing = true;
            }
            return;
        }
        if self.trailing {
            self.candidates = 0;
        }
        self.leading = false;
        for (index, field) in REQUEST_FIELDS.iter().enumerate() {
            if !value.is_ascii()
                || field
                    .as_bytes()
                    .get(self.position)
                    .is_none_or(|expected| !expected.eq_ignore_ascii_case(&(value as u8)))
            {
                self.candidates &= !(1 << index);
            }
        }
        self.position = self.position.saturating_add(value.len_utf8());
    }
    fn end_token(&mut self) {
        for (index, field) in REQUEST_FIELDS.iter().enumerate() {
            if field.len() != self.position {
                self.candidates &= !(1 << index);
            }
        }
        self.allowed[0] &= self.candidates & 0b0011 != 0;
        self.allowed[1] &= self.candidates & 0b0110 != 0;
        self.allowed[2] &= self.candidates != 0;
        self.candidates = 15;
        self.position = 0;
        self.leading = true;
        self.trailing = false;
    }
    pub(crate) fn finish(mut self) -> AllowedHeaderLists {
        self.end_token();
        AllowedHeaderLists(self.allowed)
    }
    #[cfg(test)]
    pub(crate) fn accepts(value: &str, scope: HeaderList) -> bool {
        let mut fields = Self::new();
        for value in value.chars() {
            fields.feed(value);
        }
        fields.finish().allows(scope)
    }
}

#[derive(Clone, Copy)]
pub(crate) struct AllowedHeaderLists([bool; 3]);

impl AllowedHeaderLists {
    pub(crate) fn allows(self, scope: HeaderList) -> bool {
        self.0[match scope {
            HeaderList::Get => 0,
            HeaderList::Presign => 1,
            HeaderList::Upload => 2,
        }]
    }
}

pub(crate) struct ContentLength {
    value: u64,
    digits: usize,
    leading_zero: bool,
    invalid: bool,
}
impl ContentLength {
    pub(crate) fn new() -> Self {
        Self {
            value: 0,
            digits: 0,
            leading_zero: false,
            invalid: false,
        }
    }
    pub(crate) fn feed(&mut self, byte: u8) {
        if self.digits == 0 {
            self.leading_zero = byte == b'0';
        } else if self.leading_zero {
            self.invalid = true;
        }
        self.digits = self.digits.saturating_add(1);
        if !byte.is_ascii_digit() {
            self.invalid = true;
            return;
        }
        match self
            .value
            .checked_mul(10)
            .and_then(|value| value.checked_add(u64::from(byte - b'0')))
        {
            Some(value) => self.value = value,
            None => self.invalid = true,
        }
    }
    pub(crate) fn finish(&self) -> Result<u64, u16> {
        if self.invalid || self.digits == 0 {
            Err(400)
        } else {
            Ok(self.value)
        }
    }
    #[cfg(test)]
    pub(crate) fn parse(value: &str) -> Result<u64, u16> {
        let mut length = Self::new();
        for byte in value.bytes() {
            length.feed(byte);
        }
        length.finish()
    }
}

pub(crate) type UploadTokenValue = ([u8; 32], [u8; 32]);

/// Original split_once('.') -> generation lower_hex -> exact32 -> token
/// lower_hex -> exact32 order. No temporary encoded or decoded Vec is needed.
pub(crate) struct UploadToken {
    generation: HexField,
    token: HexField,
    generation_bytes: [u8; 32],
    token_bytes: [u8; 32],
    generation_used: usize,
    token_used: usize,
    separator: bool,
}
impl UploadToken {
    pub(crate) fn new() -> Self {
        Self {
            generation: HexField::new(32),
            token: HexField::new(32),
            generation_bytes: [0; 32],
            token_bytes: [0; 32],
            generation_used: 0,
            token_used: 0,
            separator: false,
        }
    }
    pub(crate) fn feed(&mut self, byte: u8) {
        if byte == b'.' && !self.separator {
            self.separator = true;
            return;
        }
        let result = if self.separator {
            self.token.feed(byte, |value| {
                self.token_bytes[self.token_used] = value;
                self.token_used += 1;
                Ok::<(), Infallible>(())
            })
        } else {
            self.generation.feed(byte, |value| {
                self.generation_bytes[self.generation_used] = value;
                self.generation_used += 1;
                Ok::<(), Infallible>(())
            })
        };
        match result {
            Ok(()) => {}
            Err(never) => match never {},
        }
    }
    pub(crate) fn finish(self) -> Result<UploadTokenValue, u16> {
        if !self.separator {
            return Err(400);
        }
        if self.generation.finish()? != 32 {
            return Err(400);
        }
        if self.token.finish()? != 32 {
            return Err(400);
        }
        Ok((self.generation_bytes, self.token_bytes))
    }
    #[cfg(test)]
    pub(crate) fn parse(value: &str) -> Result<UploadTokenValue, u16> {
        let mut token = Self::new();
        for byte in value.bytes() {
            token.feed(byte);
        }
        token.finish()
    }
}

#[cfg(test)]
#[path = "orthogonal_blob_compact_fields_tests.rs"]
mod tests;
