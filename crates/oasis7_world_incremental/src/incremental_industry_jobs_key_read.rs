//! Closed relative-key parsing with fixed prefix storage and streaming UTF-8.
use super::*;
use crate::{incremental_semantic_key::SEMANTIC_KEY_DOMAIN, incremental_utf8_output::Utf8Output};
use std::io::{self, Write};
#[derive(Debug, Clone, Copy)]
pub(super) enum ParsedCell {
    Record,
    Column(IndustryColumnV1),
    Collection(IndustryCollectionV1),
    Text(IndustryCollectionV1, u64),
    Stack(IndustryCollectionV1, u64, IndustryStackColumnV1),
    Balance(IndustryCollectionV1),
}
impl ParsedCell {
    pub fn profile_cell(self) -> IndustryCellV1<'static> {
        match self {
            Self::Record => IndustryCellV1::Record,
            Self::Column(c) => IndustryCellV1::Column(c),
            Self::Collection(c) => IndustryCellV1::Collection(c),
            Self::Text(c, i) => IndustryCellV1::TextItem(c, i),
            Self::Stack(c, i, p) => IndustryCellV1::StackItem(c, i, p),
            Self::Balance(c) => IndustryCellV1::Balance(c, ""),
        }
    }
    // The empty text above selects ONLY the I64 value profile. Identity is the
    // fully parsed original member preimage authenticated by the actual key.
    pub fn validate(self, kind: IndustryRecordKindV1) -> Result<(), ValueTreeError> {
        valid_cell(kind.sample(), self.profile_cell())
    }
}
crate::incremental_relative_cell_key_decoder::define_relative_cell_key_decoder!(
    prefix: "industry",
    column: IndustryColumnV1,
    column_match: |column, section, field| (column.path().0.name(), column.path().1) == (section, field),
    collection: IndustryCollectionV1,
    stack_column: IndustryStackColumnV1,
);

pub(super) struct OuterKeyDecoder {
    bytes: [u8; SEMANTIC_KEY_DOMAIN.len() + 9],
    used: usize,
    pub bad: Option<&'static str>,
}
impl OuterKeyDecoder {
    pub fn new<W: Write>(_kind: IndustryRecordKindV1, _output: &mut W) -> Self {
        Self {
            bytes: [0; SEMANTIC_KEY_DOMAIN.len() + 9],
            used: 0,
            bad: None,
        }
    }
    pub fn finish(&self) -> Result<u64, ValueTreeError> {
        if let Some(reason) = self.bad {
            return Err(ValueTreeError::Invalid(reason));
        }
        let n = SEMANTIC_KEY_DOMAIN.len();
        if self.used != self.bytes.len()
            || &self.bytes[..n] != SEMANTIC_KEY_DOMAIN
            || self.bytes[n] != 2
        {
            return Err(ValueTreeError::Invalid("industry outer u64 key"));
        }
        Ok(u64::from_be_bytes(self.bytes[n + 1..].try_into().unwrap()))
    }
}
impl Write for OuterKeyDecoder {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.bytes.len() - self.used {
            self.bad = Some("industry outer key trailing bytes");
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                self.bad.unwrap(),
            ));
        }
        self.bytes[self.used..self.used + bytes.len()].copy_from_slice(bytes);
        self.used += bytes.len();
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
