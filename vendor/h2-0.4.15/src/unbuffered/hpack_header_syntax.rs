//! The original field grammar prepared for borrowed validation.

use crate::hpack::{
    header::{classify_name, HeaderKind},
    DecoderError,
};
use bytes::Bytes;
use http::{
    header::{HeaderName, HeaderValue},
    Method, StatusCode,
};

// http 1.4.2 applies its same lowercase byte table to short and long
// names. Its length limit is independent of the acceptable byte set.
const MAX_ORDINARY_NAME: usize = u16::MAX as usize;
static OCTETS: [u8; 256] = {
    let mut bytes = [0; 256];
    let mut at = 0;
    while at < bytes.len() {
        bytes[at] = at as u8;
        at += 1;
    }
    bytes
};

#[derive(Debug, Default)]
struct OctetSet([u64; 4]);

impl OctetSet {
    fn insert(&mut self, byte: u8) {
        let index = usize::from(byte);
        self.0[index / 64] |= 1 << (index % 64);
    }

    fn accepts(&self, bytes: &[u8]) -> bool {
        bytes.iter().all(|&byte| {
            let index = usize::from(byte);
            self.0[index / 64] & (1 << (index % 64)) != 0
        })
    }
}

/// Shared byte predicates derived from the native HTTP constructors.
#[derive(Debug)]
pub struct HpackHeaderSyntax {
    names: OctetSet,
    values: OctetSet,
    methods: OctetSet,
}

impl HpackHeaderSyntax {
    /// Probe the native HTTP constructors once during listener setup.
    ///
    /// A valid custom one-byte header name can briefly allocate. Reserve
    /// startup workspace before calling this method. No probed objects are
    /// retained. The resulting predicates check borrowed fields in place.
    pub fn probe() -> Self {
        let mut syntax = Self {
            names: OctetSet::default(),
            values: OctetSet::default(),
            methods: OctetSet::default(),
        };
        for (at, &byte) in OCTETS.iter().enumerate() {
            let octet = &OCTETS[at..at + 1];
            if HeaderName::from_lowercase(octet).is_ok() {
                syntax.names.insert(byte);
            }
            if HeaderValue::from_maybe_shared(Bytes::from_static(octet)).is_ok() {
                syntax.values.insert(byte);
            }
            if Method::from_bytes(octet).is_ok() {
                syntax.methods.insert(byte);
            }
        }
        syntax
    }

    /// Validate a complete literal name and select the original value codec.
    pub fn prepare_literal_name(&self, name: &[u8]) -> Result<HpackFieldSyntax<'_>, DecoderError> {
        self.prepare_name(name, false)
    }

    /// Select the value codec for a name borrowed from an existing table entry.
    pub fn prepare_indexed_name(&self, name: &[u8]) -> Result<HpackFieldSyntax<'_>, DecoderError> {
        self.prepare_name(name, true)
    }

    fn prepare_name(
        &self,
        name: &[u8],
        indexed_name: bool,
    ) -> Result<HpackFieldSyntax<'_>, DecoderError> {
        let kind = classify_name(name)?;
        if kind == HeaderKind::Ordinary
            && (name.len() > MAX_ORDINARY_NAME || !self.names.accepts(name))
        {
            return Err(DecoderError::InvalidUtf8);
        }
        Ok(HpackFieldSyntax {
            syntax: self,
            kind,
            indexed_name,
        })
    }
}

/// A verified name's value codec. Only the classifier and a reference to the
/// shared predicates are retained, so the table may move the original name.
#[derive(Debug)]
pub struct HpackFieldSyntax<'syntax> {
    syntax: &'syntax HpackHeaderSyntax,
    kind: HeaderKind,
    indexed_name: bool,
}

impl HpackFieldSyntax<'_> {
    /// Validate the complete decoded value without converting it to an owned
    /// HTTP value. Call after checking the encoded string's length and coding.
    pub fn validate_value(&self, value: &[u8]) -> Result<(), DecoderError> {
        match self.kind {
            HeaderKind::Ordinary if self.syntax.values.accepts(value) => Ok(()),
            HeaderKind::Method if !value.is_empty() && self.syntax.methods.accepts(value) => Ok(()),
            HeaderKind::Ordinary | HeaderKind::Method => Err(DecoderError::InvalidUtf8),
            HeaderKind::Status => StatusCode::from_bytes(value).map(|_| ()).map_err(|error| {
                if self.indexed_name {
                    DecoderError::InvalidStatusCode
                } else {
                    error.into()
                }
            }),
            HeaderKind::Authority
            | HeaderKind::Scheme
            | HeaderKind::Path
            | HeaderKind::Protocol => {
                std::str::from_utf8(value)?;
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hpack::Header;

    #[test]
    fn probes_match_the_native_constructors_at_all_octets_and_length_branches() {
        let syntax = HpackHeaderSyntax::probe();
        let regular = syntax.prepare_literal_name(b"x-field").unwrap();
        let method = syntax.prepare_literal_name(b":method").unwrap();

        for byte in OCTETS {
            let mut extended = [b'x'; 65];
            for name in [&[byte][..], &[b'x', byte, b'-', b'y'][..], {
                extended[64] = byte;
                &extended[..]
            }] {
                if name.starts_with(b":") {
                    continue;
                }
                ::core::assert_eq!(
                    syntax.prepare_literal_name(name).is_ok(),
                    HeaderName::from_lowercase(name).is_ok()
                );
            }
            for length in [1, 2, 15, 16] {
                let mut value = [b'x'; 16];
                value[length - 1] = byte;
                let value = &value[..length];
                ::core::assert_eq!(
                    regular.validate_value(value).is_ok(),
                    HeaderValue::from_bytes(value).is_ok()
                );
                ::core::assert_eq!(
                    method.validate_value(value).is_ok(),
                    Method::from_bytes(value).is_ok()
                );
            }
        }
        // The locked native HTTP/2 predicate permits this byte in names.
        ::core::assert!(syntax.prepare_literal_name(b"x\"y").is_ok());
        ::core::assert!(syntax.prepare_literal_name(b"x\"").is_ok());
        ::core::assert!(regular.validate_value(b"").is_ok());
        ::core::assert!(method.validate_value(b"").is_err());
        let longest = [b'x'; MAX_ORDINARY_NAME + 1];
        for name in [&longest[..MAX_ORDINARY_NAME], longest.as_slice()] {
            ::core::assert_eq!(
                syntax.prepare_literal_name(name).is_ok(),
                HeaderName::from_lowercase(name).is_ok()
            );
        }
    }

    #[test]
    fn borrowed_validation_keeps_native_pseudo_and_indexed_status_errors() {
        let syntax = HpackHeaderSyntax::probe();
        for name in [
            b"".as_slice(),
            b":",
            b":missing",
            b":Authority",
            b":authority",
            b":scheme",
            b":path",
            b":protocol",
            b":method",
            b":status",
            b"content-type",
            b"x\"native",
        ] {
            for value in [
                b"".as_slice(),
                b"\xff",
                b"\0",
                b"\t",
                b"\xc3\xa9",
                b"\xc3",
                b"200",
                b"020",
                b"4040",
                b"999",
                b"GET",
            ] {
                let native = Header::new(Bytes::from_static(name), Bytes::from_static(value));
                ::core::assert_eq!(
                    syntax
                        .prepare_literal_name(name)
                        .and_then(|kind| kind.validate_value(value)),
                    native.map(|_| ())
                );
                if let Ok(header) =
                    Header::new(Bytes::from_static(name), Bytes::from_static(b"200"))
                {
                    let indexed = header.name().into_entry(Bytes::from_static(value));
                    ::core::assert_eq!(
                        syntax
                            .prepare_indexed_name(name)
                            .and_then(|kind| kind.validate_value(value)),
                        indexed.map(|_| ())
                    );
                }
            }
        }

        ::core::assert_eq!(
            syntax
                .prepare_literal_name(b":status")
                .unwrap()
                .validate_value(b"020"),
            Err(DecoderError::InvalidUtf8)
        );
        ::core::assert_eq!(
            syntax
                .prepare_indexed_name(b":status")
                .unwrap()
                .validate_value(b"020"),
            Err(DecoderError::InvalidStatusCode)
        );
    }
}
