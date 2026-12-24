//! Shared declarative macro for closed relative-key streaming decoders with
//! fixed prefix storage and single-byte framing consumption.
#[doc(hidden)]
#[macro_export]
macro_rules! define_relative_cell_key_decoder {
    (
        prefix: $prefix:literal,
        column: $Column:ty,
        column_match: |$col:ident, $c_sec:ident, $c_field:ident| $col_match:expr,
        collection: $Collection:ty,
        stack_column: $StackColumn:ty $(,)?
    ) => {
        enum ParseError {
            More,
            Bad(&'static str),
        }
        struct Cursor<'a> {
            bytes: &'a [u8],
            offset: usize,
        }
        impl<'a> Cursor<'a> {
            fn take(&mut self, n: usize) -> Result<&'a [u8], ParseError> {
                let end = self
                    .offset
                    .checked_add(n)
                    .ok_or(ParseError::Bad(concat!($prefix, " key framing")))?;
                let bytes = self.bytes.get(self.offset..end).ok_or(ParseError::More)?;
                self.offset = end;
                Ok(bytes)
            }
            fn byte(&mut self) -> Result<u8, ParseError> {
                Ok(self.take(1)?[0])
            }
            fn integer(&mut self) -> Result<u64, ParseError> {
                Ok(u64::from_be_bytes(self.take(8)?.try_into().unwrap()))
            }
            fn name(&mut self) -> Result<&'a str, ParseError> {
                if self.byte()? != 1 {
                    return Err(ParseError::Bad(concat!($prefix, " static key token")));
                }
                let n = self.integer()?;
                if n > 128 {
                    return Err(ParseError::Bad(concat!($prefix, " static key length")));
                }
                std::str::from_utf8(self.take(n as usize)?)
                    .map_err(|_| ParseError::Bad(concat!($prefix, " static key UTF-8")))
            }
        }
        enum Head {
            Exact(ParsedCell, usize),
            Map(ParsedCell, usize, u64),
        }
        fn head(bytes: &[u8]) -> Result<Head, ParseError> {
            let common = bytes.len().min(SEMANTIC_KEY_DOMAIN.len());
            if bytes[..common] != SEMANTIC_KEY_DOMAIN[..common] {
                return Err(ParseError::Bad(concat!($prefix, " key domain")));
            }
            let mut c = Cursor { bytes, offset: 0 };
            c.take(SEMANTIC_KEY_DOMAIN.len())?;
            let mut depth = 0;
            let mut tag = c.byte()?;
            while tag == 5 {
                depth += 1;
                if depth > 4 {
                    return Err(ParseError::Bad(concat!($prefix, " key depth")));
                }
                tag = c.byte()?;
            }
            if tag != 0 {
                return Err(ParseError::Bad(concat!($prefix, " relative key root")));
            }
            if depth == 0 {
                return Ok(Head::Exact(ParsedCell::Record, c.offset));
            }
            if !matches!(depth, 2..=4) {
                return Err(ParseError::Bad(concat!($prefix, " relative key path")));
            }
            let $c_sec = c.name()?;
            let $c_field = c.name()?;
            if depth == 2 {
                let column = <$Column>::ALL
                    .into_iter()
                    .find(|$col| $col_match)
                    .ok_or(ParseError::Bad(concat!($prefix, " column whitelist")))?;
                return Ok(Head::Exact(ParsedCell::Column(column), c.offset));
            }
            let collection = <$Collection>::ALL
                .into_iter()
                .find(|collection| collection.path() == ($c_sec, $c_field))
                .ok_or(ParseError::Bad(concat!($prefix, " collection whitelist")))?;
            if depth == 4 {
                if c.byte()? != 2 {
                    return Err(ParseError::Bad(concat!($prefix, " stack index token")));
                }
                let index = c.integer()?;
                let part = match c.name()? {
                    "kind" => <$StackColumn>::Kind,
                    "amount" => <$StackColumn>::Amount,
                    _ => return Err(ParseError::Bad(concat!($prefix, " stack column"))),
                };
                return Ok(Head::Exact(
                    ParsedCell::Stack(collection, index, part),
                    c.offset,
                ));
            }
            match c.byte()? {
                0 => Ok(Head::Exact(ParsedCell::Collection(collection), c.offset)),
                2 => {
                    let index = c.integer()?;
                    Ok(Head::Exact(ParsedCell::Text(collection, index), c.offset))
                }
                1 => {
                    let length = c.integer()?;
                    Ok(Head::Map(ParsedCell::Balance(collection), c.offset, length))
                }
                _ => Err(ParseError::Bad(concat!($prefix, " member key token"))),
            }
        }
        pub(super) struct CellKeyDecoder<'a, W> {
            prefix: [u8; 512],
            used: usize,
            remaining: Option<u64>,
            cell: Option<ParsedCell>,
            text: Utf8Output<'a, W>,
            done: bool,
            pub bad: Option<&'static str>,
        }
        impl<'a, W: Write> CellKeyDecoder<'a, W> {
            pub fn new(output: &'a mut W) -> Self {
                Self {
                    prefix: [0; 512],
                    used: 0,
                    remaining: None,
                    cell: None,
                    text: Utf8Output::new(output, concat!($prefix, " member key UTF-8")),
                    done: false,
                    bad: None,
                }
            }
            fn fail(&mut self, reason: &'static str) -> io::Error {
                self.bad = Some(reason);
                io::Error::new(io::ErrorKind::InvalidData, reason)
            }
            pub fn finish(&self) -> Result<ParsedCell, ValueTreeError> {
                if let Some(reason) = self.bad {
                    return Err(ValueTreeError::Invalid(reason));
                }
                if !self.done || !self.text.is_complete() {
                    return Err(ValueTreeError::Invalid(concat!($prefix, " key truncated")));
                }
                self.cell
                    .ok_or(ValueTreeError::Invalid(concat!($prefix, " key empty")))
            }
        }
        impl<W: Write> Write for CellKeyDecoder<'_, W> {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                if bytes.is_empty() {
                    return Ok(0);
                }
                if self.done {
                    return Err(self.fail(concat!($prefix, " key trailing bytes")));
                }
                if let Some(remaining) = self.remaining {
                    let take = (remaining as u128).min(bytes.len() as u128) as usize;
                    let n = self.text.write(&bytes[..take])?;
                    self.remaining = Some(remaining - n as u64);
                    if n as u64 == remaining {
                        if !self.text.is_complete() {
                            return Err(self.fail(concat!($prefix, " member key UTF-8")));
                        }
                        self.done = true;
                    }
                    return Ok(n);
                }
                // Consume only framing before touching the fallible text sink. A
                // retried Interrupted write can then never replay an accepted prefix.
                if self.used == self.prefix.len() {
                    return Err(self.fail(concat!($prefix, " key prefix bound")));
                }
                self.prefix[self.used] = bytes[0];
                self.used += 1;
                match head(&self.prefix[..self.used]) {
                    Err(ParseError::More) => {}
                    Err(ParseError::Bad(reason)) => return Err(self.fail(reason)),
                    Ok(Head::Exact(cell, length)) => {
                        debug_assert_eq!(self.used, length);
                        self.cell = Some(cell);
                        self.done = true;
                    }
                    Ok(Head::Map(cell, start, length)) => {
                        debug_assert_eq!(self.used, start);
                        self.cell = Some(cell);
                        self.remaining = Some(length);
                        self.done = length == 0;
                    }
                }
                Ok(1)
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
    };
}
#[doc(hidden)]
pub use crate::define_relative_cell_key_decoder;
