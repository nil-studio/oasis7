//! Original material only; every value remains provisional until both reads
//! verify the same hash/length and the second read matches canonical bytes.
use super::*;
use oasis7_cas::{HashAlgorithm, decode_local_blob_with};
use serde_cbor::de::{EitherLifetime, IoRead, Read as CborRead};
use std::io::{self, Read, Seek, Write};

fn invalid_stream<E>(_: E) -> BftSignerErrorV3 {
    invalid("original admission stream validation failed")
}

// Only the exact typed serializer's shape can pass the final canonical read.
// Enforce that shape during the pinned decoder's actual read, so an attacker
// cannot route a large byte string into a Field/Variant error formatter.
#[derive(Clone, Copy)]
enum Shape {
    Map(&'static [(&'static str, Shape)]),
    Key(&'static str),
    Text,
    Uint,
    Bytes,
    Objects,
    Repeat(u64),
}
use Shape::*;

const SOURCE: Shape = Map(&[
    ("binding_digest", Text),
    ("handoff_digest", Text),
    ("material_source_digest", Text),
]);
const KEY: Shape = Map(&[
    ("ledger_origin_digest", Text),
    ("height", Uint),
    ("header_id", Text),
]);
const REFERENCE: Shape = Map(&[("digest", Text), ("bytes", Uint)]);
const OBJECT: Shape = Map(&[("kind", Text), ("reference", REFERENCE), ("bytes", Bytes)]);
const INPUT: Shape = Map(&[
    ("schema_version", Uint),
    ("source", SOURCE),
    ("key", KEY),
    ("publication_reservation_bytes", Uint),
    ("objects", Objects),
]);

#[derive(Clone, Copy)]
enum Pending {
    Header,
    Length(Shape, usize),
    Payload(Shape, usize),
    Invalid,
}

fn token_error() -> serde_cbor::Error {
    <serde_cbor::Error as serde::de::Error>::custom("original canonical token bound")
}

/// The stack contains only the outstanding fields of the fixed schema, plus
/// one counter for objects. No allocation scales with a claimed container size.
struct BoundedRead<R: Read> {
    inner: IoRead<R>,
    stack: Vec<Shape>,
    pending: Pending,
}
impl<R: Read> BoundedRead<R> {
    fn new(reader: R) -> Self {
        Self::with_shape(reader, INPUT)
    }
    fn with_shape(reader: R, shape: Shape) -> Self {
        Self {
            inner: IoRead::new(reader),
            stack: vec![shape],
            pending: Pending::Header,
        }
    }
    fn expand_repeat(&mut self) {
        if let Some(Repeat(n)) = self.stack.last().copied() {
            self.stack.pop();
            if n > 1 {
                self.stack.push(Repeat(n - 1));
            }
            self.stack.push(OBJECT);
        }
    }
    fn check_header(&self, byte: u8) -> serde_cbor::Result<Shape> {
        let shape = self.stack.last().copied().ok_or_else(token_error)?;
        let major = match shape {
            Uint => 0,
            Bytes => 2,
            Key(_) | Text => 3,
            Objects => 4,
            Map(_) => 5,
            Repeat(_) => return Err(token_error()),
        };
        // Tags, indefinite forms, packed keys, legacy enum arrays/maps and
        // other alternative representations cannot be canonical originals.
        if byte >> 5 != major || byte & 31 > 27 {
            return Err(token_error());
        }
        Ok(shape)
    }
    fn finish_header(&mut self, shape: Shape, n: u64) -> serde_cbor::Result<()> {
        self.pending = Pending::Header;
        match shape {
            Uint => {}
            Map(fields) if n == fields.len() as u64 => {
                for (key, value) in fields.iter().rev() {
                    self.stack.push(*value);
                    self.stack.push(Key(key));
                }
            }
            Objects if n <= (MAX_DEPENDENCIES + 2) as u64 => {
                if n != 0 {
                    self.stack.push(Repeat(n));
                }
            }
            Key(key) if n == key.len() as u64 => {
                self.pending = Pending::Payload(shape, key.len());
            }
            Text if n <= 32 * 1024 => {
                self.pending = Pending::Payload(shape, n as usize);
            }
            Bytes if n <= BFT_PRIVATE_RETENTION_INPUT_MAX_DEPENDENCY_OBJECT_BYTES_V1 as u64 => {
                self.pending = Pending::Payload(shape, n as usize);
            }
            _ => return Err(token_error()),
        }
        Ok(())
    }
    fn finish_length(&mut self, shape: Shape, bytes: &[u8]) -> serde_cbor::Result<()> {
        let n = bytes.iter().fold(0u64, |n, b| (n << 8) | u64::from(*b));
        let minimum = match bytes.len() {
            1 => 24,
            2 => 256,
            4 => 65536,
            8 => 1u64 << 32,
            _ => return Err(token_error()),
        };
        if n < minimum {
            return Err(token_error());
        }
        self.finish_header(shape, n)
    }
}
impl<'de, R: Read> CborRead<'de> for BoundedRead<R> {
    fn next(&mut self) -> serde_cbor::Result<Option<u8>> {
        let Some(byte) = self.inner.next()? else {
            return Ok(None);
        };
        match self.pending {
            Pending::Length(shape, 1) => self.finish_length(shape, &[byte])?,
            Pending::Header => {
                self.expand_repeat();
                let shape = self.check_header(byte)?;
                self.stack.pop();
                match byte & 31 {
                    n @ 0..=23 => self.finish_header(shape, u64::from(n))?,
                    n @ 24..=27 => self.pending = Pending::Length(shape, 1 << (n - 24)),
                    _ => return Err(token_error()),
                }
            }
            _ => return Err(token_error()),
        }
        Ok(Some(byte))
    }
    fn peek(&mut self) -> serde_cbor::Result<Option<u8>> {
        if !matches!(self.pending, Pending::Header) {
            return Err(token_error());
        }
        self.expand_repeat();
        let byte = self.inner.peek()?;
        if let Some(byte) = byte {
            self.check_header(byte)?;
        } else if !self.stack.is_empty() {
            return Err(token_error());
        }
        Ok(byte)
    }
    fn clear_buffer(&mut self) {
        self.inner.clear_buffer();
    }
    fn read_to_buffer(&mut self, n: usize) -> serde_cbor::Result<()> {
        let Pending::Payload(shape, expected) = self.pending else {
            return Err(token_error());
        };
        if n != expected {
            return Err(token_error());
        }
        self.inner.read_to_buffer(n)?;
        if let Key(key) = shape {
            let matches_key = match self.inner.take_buffer() {
                EitherLifetime::Short(bytes) => bytes == key.as_bytes(),
                EitherLifetime::Long(bytes) => bytes == key.as_bytes(),
            };
            if !matches_key {
                return Err(token_error());
            }
        }
        self.pending = Pending::Header;
        Ok(())
    }
    fn take_buffer<'a>(&'a mut self) -> EitherLifetime<'a, 'de> {
        self.inner.take_buffer()
    }
    fn read_into(&mut self, bytes: &mut [u8]) -> serde_cbor::Result<()> {
        let Pending::Length(shape, n) = self.pending else {
            return Err(token_error());
        };
        if bytes.len() != n {
            return Err(token_error());
        }
        self.inner.read_into(bytes)?;
        self.finish_length(shape, bytes)
    }
    fn discard(&mut self) {
        // No canonical unit enum or definite map/array requires discard.
        // The legacy enum and indefinite branches fail at peek, before this.
        self.pending = Pending::Invalid;
        self.inner.discard();
    }
    fn offset(&self) -> u64 {
        self.inner.offset()
    }
}

struct CompareReader<'a>(&'a mut dyn Read);
impl Write for CompareReader<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let mut buffer = [0; 16 * 1024];
        for chunk in bytes.chunks(buffer.len()) {
            self.0.read_exact(&mut buffer[..chunk.len()])?;
            if &buffer[..chunk.len()] != chunk {
                return Err(io::Error::other("noncanonical original admission input"));
            }
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn read_verified<R: Read + Seek, T>(
    expected: &BftPrivateRetentionAdmissionInputRefV1,
    reader: &mut R,
    consume: impl FnOnce(&mut dyn Read) -> io::Result<T>,
) -> Result<T, BftSignerErrorV3> {
    reader.rewind().map_err(invalid_stream)?;
    let (value, receipt) = decode_local_blob_with(
        HashAlgorithm::Blake3,
        &expected.object.digest,
        reader.take(expected.object.bytes * 2 + 4096),
        expected.object.bytes as usize,
        // Existing CAS level-3 encodings fit this history bound. Window
        // memory is <=8MiB; token scratch is bounded separately above.
        Some(23),
        consume,
    )
    .map_err(invalid_stream)?;
    if receipt.decoded_bytes as u64 != expected.object.bytes {
        return Err(invalid("original admission stream length mismatch"));
    }
    Ok(value)
}

impl BftPrivateRetentionAdmissionInputV1 {
    /// Read an independently authorized original from a seekable private
    /// staging file or a freshly opened CAS descriptor. No full raw Vec is
    /// retained beside the owned input. This neither publishes nor grants read
    /// permission. Both passes start at zero and require the exact original.
    pub fn from_canonical_reader<R: Read + Seek>(
        expected: &BftPrivateRetentionAdmissionInputRefV1,
        mut reader: R,
    ) -> Result<Self, BftSignerErrorV3> {
        expected.validate()?;
        let input = read_verified(expected, &mut reader, |stream| {
            let mut decoder = serde_cbor::Deserializer::new(BoundedRead::new(stream));
            let input = Self::deserialize(&mut decoder).map_err(io::Error::other)?;
            decoder.end().map_err(io::Error::other)?;
            Ok(input)
        })?;
        expected.validate_input(&input)?;
        // The first decoder, token scratch and zstd history have ended. Reuse
        // the same descriptor; an altered/truncated second read cannot release
        // the provisional input even if the first hash was valid.
        read_verified(expected, &mut reader, |stream| {
            serde_cbor::to_writer(CompareReader(stream), &input).map_err(io::Error::other)
        })?;
        Ok(input)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reject_header(shape: Shape, header: &[u8], consumed: u64) {
        let mut source = io::Cursor::new(header);
        let mut decoder =
            serde_cbor::Deserializer::new(BoundedRead::with_shape(&mut source, shape));
        assert!(serde::de::IgnoredAny::deserialize(&mut decoder).is_err());
        drop(decoder);
        assert_eq!(source.position(), consumed, "no payload read");
    }

    #[test]
    fn original_stream_tokens_reject_oversize_before_payload_reads() {
        let maximum = BFT_PRIVATE_RETENTION_INPUT_MAX_DEPENDENCY_OBJECT_BYTES_V1;
        for length in [maximum as u64 + 1, u64::MAX] {
            let mut header = vec![0x5b];
            header.extend_from_slice(&length.to_be_bytes());
            reject_header(Bytes, &header, 9);
        }
        for header in [&[0x5f, 0x5a][..], &[0x7f, 0x7a]] {
            reject_header(if header[0] == 0x5f { Bytes } else { Text }, header, 1);
        }
        for header in [
            &[0x7a, 0, 1, 0, 0][..],
            &[0x79, 0x80, 1],
            &[0x7b, 0, 0, 0, 1, 0, 0, 0, 0],
        ] {
            reject_header(Text, header, header.len() as u64);
        }
        for header in [&[0x58, 0x18][..], &[0x59, 0, 1], &[0x5a, 0, 0, 0, 1]] {
            reject_header(Key("objects"), header, 1);
            reject_header(Text, header, 1);
        }
        // The old enum parser consumed the array header through peek/discard.
        let mut source = io::Cursor::new([0x98, 0x18, 0x7a, 0, 1, 0, 0]);
        let mut decoder = serde_cbor::Deserializer::new(BoundedRead::with_shape(&mut source, Text));
        assert!(BftPrivateRetentionInputObjectKindV1::deserialize(&mut decoder).is_err());
        drop(decoder);
        assert_eq!(source.position(), 1);
        // Nonminimal one-byte length and truncated wide control headers.
        reject_header(Text, &[0x78, 0x17], 2);
        reject_header(Text, &[0x7a, 0], 2);
    }
}
