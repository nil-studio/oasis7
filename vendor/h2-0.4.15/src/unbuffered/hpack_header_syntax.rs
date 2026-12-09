//! The original field grammar prepared for borrowed validation.

use crate::hpack::{
    header::{classify_name, HeaderKind, MAX_PSEUDO_NAME_LEN},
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
        let mut check = self.begin_literal_name();
        check.feed(name);
        check.finish()
    }

    /// Start validation of a new name across decoded HPACK fragments.
    pub fn begin_literal_name(&self) -> HpackNameSyntax<'_> {
        HpackNameSyntax {
            syntax: self,
            state: NameState::Empty,
        }
    }

    /// Select the value codec for a name borrowed from an existing table entry.
    pub fn prepare_indexed_name(&self, name: &[u8]) -> Result<HpackFieldSyntax<'_>, DecoderError> {
        let mut field = self.prepare_literal_name(name)?;
        field.indexed_name = true;
        Ok(field)
    }
}

#[derive(Debug)]
enum NameState {
    Empty,
    Ordinary(usize),
    Pseudo {
        bytes: [u8; MAX_PSEUDO_NAME_LEN],
        used: usize,
    },
    Invalid(DecoderError),
}

/// A literal name's borrowed syntax cursor. Ordinary names retain a length.
/// Pseudo-header names retain at most the length of the longest native name.
#[derive(Debug)]
pub struct HpackNameSyntax<'syntax> {
    syntax: &'syntax HpackHeaderSyntax,
    state: NameState,
}

impl<'syntax> HpackNameSyntax<'syntax> {
    /// Observe decoded bytes and defer any syntax errors until finish.
    pub fn feed(&mut self, bytes: &[u8]) {
        let Some((&first, _)) = bytes.split_first() else {
            return;
        };
        if let NameState::Empty = self.state {
            self.state = if first == b':' {
                NameState::Pseudo {
                    bytes: [0; MAX_PSEUDO_NAME_LEN],
                    used: 0,
                }
            } else {
                NameState::Ordinary(0)
            };
        }
        match &mut self.state {
            NameState::Ordinary(used) => {
                if bytes.len() > MAX_ORDINARY_NAME - *used || !self.syntax.names.accepts(bytes) {
                    self.state = NameState::Invalid(DecoderError::InvalidUtf8);
                } else {
                    *used += bytes.len();
                }
            }
            NameState::Pseudo {
                bytes: retained,
                used,
            } => {
                if bytes.len() > retained.len() - *used {
                    self.state = NameState::Invalid(DecoderError::InvalidPseudoheader);
                } else {
                    retained[*used..*used + bytes.len()].copy_from_slice(bytes);
                    *used += bytes.len();
                }
            }
            NameState::Empty | NameState::Invalid(_) => {}
        }
    }

    /// Select the native value codec or return the deferred name error.
    ///
    /// Both literal strings' HPACK lengths and coding take precedence over
    /// name syntax. A caller can prepare the value codec as soon as the name
    /// is decoded and must defer any name error until both strings are decoded.
    pub fn finish(self) -> Result<HpackFieldSyntax<'syntax>, DecoderError> {
        let kind = match self.state {
            NameState::Empty => classify_name(&[])?,
            NameState::Ordinary(_) => HeaderKind::Ordinary,
            NameState::Pseudo { bytes, used } => classify_name(&bytes[..used])?,
            NameState::Invalid(error) => return Err(error),
        };
        Ok(HpackFieldSyntax {
            syntax: self.syntax,
            kind,
            indexed_name: false,
        })
    }
}

/// A verified name's value codec. Only the classifier and a reference to the
/// shared predicates are retained, so the table may move the original name.
#[derive(Clone, Copy, Debug)]
pub struct HpackFieldSyntax<'syntax> {
    syntax: &'syntax HpackHeaderSyntax,
    kind: HeaderKind,
    indexed_name: bool,
}

impl<'syntax> HpackFieldSyntax<'syntax> {
    /// Start validation of the decoded value for this prepared name.
    pub fn begin_value(&self) -> HpackValueSyntax<'syntax> {
        HpackValueSyntax {
            field: *self,
            tail: [0; 4],
            used: 0,
            seen: false,
            invalid: false,
        }
    }

    /// Validate the complete decoded value without converting it to an owned
    /// HTTP value. Call after checking the encoded string's length and coding.
    pub fn validate_value(&self, value: &[u8]) -> Result<(), DecoderError> {
        let mut check = self.begin_value();
        check.feed(value);
        check.finish()
    }
}

/// A prepared field's allocation-free validation over decoded fragments.
#[derive(Debug)]
pub struct HpackValueSyntax<'syntax> {
    field: HpackFieldSyntax<'syntax>,
    tail: [u8; 4],
    used: usize,
    seen: bool,
    invalid: bool,
}

impl HpackValueSyntax<'_> {
    /// Observe decoded bytes. Syntax rejection is returned by finish after
    /// the string's declared length and coding have been checked.
    pub fn feed(&mut self, bytes: &[u8]) {
        if self.invalid {
            return;
        }
        self.seen |= !bytes.is_empty();
        match self.field.kind {
            HeaderKind::Ordinary => self.invalid = !self.field.syntax.values.accepts(bytes),
            HeaderKind::Method => self.invalid = !self.field.syntax.methods.accepts(bytes),
            HeaderKind::Status => {
                if bytes.len() > 3 - self.used {
                    self.invalid = true;
                } else {
                    self.tail[self.used..self.used + bytes.len()].copy_from_slice(bytes);
                    self.used += bytes.len();
                }
            }
            HeaderKind::Authority
            | HeaderKind::Scheme
            | HeaderKind::Path
            | HeaderKind::Protocol => {
                for &byte in bytes {
                    self.tail[self.used] = byte;
                    self.used += 1;
                    match std::str::from_utf8(&self.tail[..self.used]) {
                        Ok(_) => self.used = 0,
                        Err(error) if error.error_len().is_none() => {}
                        Err(_) => {
                            self.invalid = true;
                            break;
                        }
                    }
                }
            }
        }
    }

    /// Return the native field value verdict for the complete representation.
    pub fn finish(self) -> Result<(), DecoderError> {
        let status_error = || {
            if self.field.indexed_name {
                DecoderError::InvalidStatusCode
            } else {
                DecoderError::InvalidUtf8
            }
        };
        match self.field.kind {
            HeaderKind::Status if self.invalid => Err(status_error()),
            HeaderKind::Status => StatusCode::from_bytes(&self.tail[..self.used])
                .map(|_| ())
                .map_err(|_| status_error()),
            HeaderKind::Method if !self.seen => Err(DecoderError::InvalidUtf8),
            _ if self.invalid || self.used != 0 => Err(DecoderError::InvalidUtf8),
            _ => Ok(()),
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
            let native = HeaderName::from_lowercase(name)
                .map(|_| ())
                .map_err(|_| DecoderError::InvalidUtf8);
            for split in [0, 1, 63, 64, MAX_ORDINARY_NAME - 1, MAX_ORDINARY_NAME] {
                let mut check = syntax.begin_literal_name();
                check.feed(&name[..split]);
                check.feed(&name[split..]);
                ::core::assert_eq!(check.finish().map(|_| ()), native);
            }
        }
    }

    #[test]
    fn borrowed_validation_keeps_native_pseudo_and_indexed_status_errors() {
        let syntax = HpackHeaderSyntax::probe();
        for name in [
            b"".as_slice(),
            b":",
            b":a",
            b":missing",
            b":Authority",
            b":authority",
            b":authorityx",
            b":scheme",
            b":path",
            b":protocol",
            b":method",
            b":method\0",
            b":\xff",
            b":status",
            b"content-type",
            b"x\"native",
            b"x:field",
            b"x\0field",
            b"x\xfffield",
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
                let native =
                    Header::new(Bytes::from_static(name), Bytes::from_static(value)).map(|_| ());
                for split in 0..=name.len() {
                    let mut check = syntax.begin_literal_name();
                    check.feed(&name[..split]);
                    check.feed(&[]);
                    check.feed(&name[split..]);
                    let validated = check.finish().and_then(|field| {
                        let mut value_check = field.begin_value();
                        for byte in value.chunks(1) {
                            value_check.feed(byte);
                        }
                        value_check.finish()
                    });
                    ::core::assert_eq!(validated, native);
                }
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

    #[test]
    fn field_value_validation_survives_each_fragment_boundary() {
        let syntax = HpackHeaderSyntax::probe();
        for name in [
            b":authority".as_slice(),
            b":method",
            b":status",
            b"transfer-encoding",
        ] {
            let native_name =
                Header::new(Bytes::from_static(name), Bytes::from_static(b"200")).unwrap();
            let prepared = syntax.prepare_indexed_name(name).unwrap();
            for value in [
                b"".as_slice(),
                b"012",
                b"200",
                b"2000",
                b"OPTI ONS",
                b"OPTIONS",
                b"ab\xf0\x9f\x90\x88cd",
                b"ab\xf0\x9f\x90",
                b"\xed\xa0\x80",
                b"field\nvalue",
            ] {
                let native = native_name
                    .name()
                    .into_entry(Bytes::from_static(value))
                    .map(|_| ());
                for split in 0..=value.len() {
                    let mut check = prepared.begin_value();
                    check.feed(&value[..split]);
                    check.feed(&value[split..]);
                    ::core::assert_eq!(check.finish(), native);
                }
            }
        }
    }
}
