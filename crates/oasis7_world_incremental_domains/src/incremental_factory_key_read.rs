//! Closed relative-key parsing with fixed prefix storage and streaming UTF-8.
use super::*;
use crate::{incremental_semantic_key::SEMANTIC_KEY_DOMAIN, incremental_utf8_output::Utf8Output};
use std::io::{self, Write};
#[derive(Debug, Clone, Copy)]
pub(super) enum ParsedCell {
    Record,
    Column(FactoryColumnV1),
    Collection(FactoryCollectionV1),
    Text(FactoryCollectionV1, u64),
    Stack(FactoryCollectionV1, u64, FactoryStackColumnV1),
    Balance(FactoryCollectionV1),
}
impl ParsedCell {
    pub fn profile_cell(self) -> FactoryCellV1<'static> {
        match self {
            Self::Record => FactoryCellV1::Record,
            Self::Column(c) => FactoryCellV1::Column(c),
            Self::Collection(c) => FactoryCellV1::Collection(c),
            Self::Text(c, i) => FactoryCellV1::TextItem(c, i),
            Self::Stack(c, i, p) => FactoryCellV1::StackItem(c, i, p),
            Self::Balance(c) => FactoryCellV1::Balance(c, ""),
        }
    }
    // The empty text above selects ONLY the I64 value profile. Identity is the
    // fully parsed original member preimage authenticated by the actual key.
    pub fn validate(self, kind: FactoryRecordKindV1) -> Result<(), ValueTreeError> {
        valid_cell(kind.sample(), self.profile_cell())
    }
}
crate::incremental_relative_cell_key_decoder::define_relative_cell_key_decoder!(
    prefix: "factory",
    column: FactoryColumnV1,
    column_match: |column, section, field| column.path() == (section, field),
    collection: FactoryCollectionV1,
    stack_column: FactoryStackColumnV1,
);
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FactoryOuterKeyInfoV1 {
    Text { utf8_bytes: u64 },
    Unsigned(u64),
}
pub(super) struct OuterKeyDecoder<'a, W> {
    header: [u8; SEMANTIC_KEY_DOMAIN.len() + 9],
    used: usize,
    text: Utf8Output<'a, W>,
    kind: FactoryRecordKindV1,
    remaining: u64,
    info: Option<FactoryOuterKeyInfoV1>,
    done: bool,
    pub bad: Option<&'static str>,
}
impl<'a, W: Write> OuterKeyDecoder<'a, W> {
    pub fn new(kind: FactoryRecordKindV1, output: &'a mut W) -> Self {
        Self {
            header: [0; SEMANTIC_KEY_DOMAIN.len() + 9],
            used: 0,
            text: Utf8Output::new(output, "factory outer key UTF-8"),
            kind,
            remaining: 0,
            info: None,
            done: false,
            bad: None,
        }
    }
    fn fail(&mut self, reason: &'static str) -> io::Error {
        self.bad = Some(reason);
        io::Error::new(io::ErrorKind::InvalidData, reason)
    }
    pub fn finish(&self) -> Result<FactoryOuterKeyInfoV1, ValueTreeError> {
        if let Some(reason) = self.bad {
            return Err(ValueTreeError::Invalid(reason));
        }
        if !self.done || !self.text.is_complete() {
            return Err(ValueTreeError::Invalid("factory outer key truncated"));
        }
        self.info
            .ok_or(ValueTreeError::Invalid("factory outer key empty"))
    }
}
impl<W: Write> Write for OuterKeyDecoder<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        if self.done {
            return Err(self.fail("factory outer key trailing bytes"));
        }
        if self.used < self.header.len() {
            let take = bytes.len().min(self.header.len() - self.used);
            self.header[self.used..self.used + take].copy_from_slice(&bytes[..take]);
            self.used += take;
            if self.used == self.header.len() {
                let p = SEMANTIC_KEY_DOMAIN.len();
                if &self.header[..p] != SEMANTIC_KEY_DOMAIN {
                    return Err(self.fail("factory outer key domain"));
                }
                let value = u64::from_be_bytes(self.header[p + 1..].try_into().unwrap());
                match (self.kind, self.header[p]) {
                    (FactoryRecordKindV1::Factory, 1) => {
                        self.remaining = value;
                        self.info = Some(FactoryOuterKeyInfoV1::Text { utf8_bytes: value });
                        self.done = value == 0;
                    }
                    (FactoryRecordKindV1::Build, 2) => {
                        self.info = Some(FactoryOuterKeyInfoV1::Unsigned(value));
                        self.done = true;
                    }
                    _ => return Err(self.fail("factory outer key type")),
                }
            }
            return Ok(take);
        }
        let take = (self.remaining as u128).min(bytes.len() as u128) as usize;
        let written = self.text.write(&bytes[..take])?;
        self.remaining -= written as u64;
        if self.remaining == 0 {
            if !self.text.is_complete() {
                return Err(self.fail("factory outer key UTF-8"));
            }
            self.done = true;
        }
        Ok(written)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.text.flush()
    }
}
