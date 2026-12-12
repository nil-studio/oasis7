use super::{header::BytesStr, huffman, Header};
use crate::frame;

use bytes::{Buf, Bytes, BytesMut};
use http::header;
use http::method::{self, Method};
use http::status::{self, StatusCode};

use std::cmp;
use std::collections::VecDeque;
use std::io::Cursor;
use std::ops::ControlFlow;
use std::str::Utf8Error;

/// Decodes headers using HPACK
#[derive(Debug)]
pub struct Decoder {
    // Protocol indicated that the max table size will update
    max_size_update: Option<usize>,
    last_max_update: usize,
    table: Table,
    buffer: BytesMut,
}

/// Represents all errors that can be encountered while performing the decoding
/// of an HPACK header set.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum DecoderError {
    /// The first octet does not select a supported HPACK representation.
    InvalidRepresentation,
    /// An integer decoder received an invalid prefix width.
    InvalidIntegerPrefix,
    /// The index does not select a retained static or dynamic entry.
    InvalidTableIndex,
    /// The Huffman coding or its terminal padding is invalid.
    InvalidHuffmanCode,
    /// The field bytes fail the codec's UTF-8 or HTTP syntax checks.
    InvalidUtf8,
    /// The indexed status pseudo-header carries an invalid status code.
    InvalidStatusCode,
    /// The field carries an unsupported pseudo-header.
    InvalidPseudoheader,
    /// The stream requests an invalid dynamic table size update.
    InvalidMaxDynamicSize,
    /// The encoded integer exceeds the range of the native HPACK decoder.
    IntegerOverflow,
    /// The current input ends before the planned HPACK field is complete.
    NeedMore(NeedMore),
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum NeedMore {
    UnexpectedEndOfStream,
    IntegerUnderflow,
    StringUnderflow,
}

/// The HPACK representation selected by the first encoded octet.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Representation {
    /// Indexed header field representation
    ///
    /// An indexed header field representation identifies an entry in either the
    /// static table or the dynamic table (see Section 2.3).
    ///
    /// # Header encoding
    ///
    /// ```text
    ///   0   1   2   3   4   5   6   7
    /// +---+---+---+---+---+---+---+---+
    /// | 1 |        Index (7+)         |
    /// +---+---------------------------+
    /// ```
    Indexed,

    /// Literal Header Field with Incremental Indexing
    ///
    /// A literal header field with incremental indexing representation results
    /// in appending a header field to the decoded header list and inserting it
    /// as a new entry into the dynamic table.
    ///
    /// # Header encoding
    ///
    /// ```text
    ///   0   1   2   3   4   5   6   7
    /// +---+---+---+---+---+---+---+---+
    /// | 0 | 1 |      Index (6+)       |
    /// +---+---+-----------------------+
    /// | H |     Value Length (7+)     |
    /// +---+---------------------------+
    /// | Value String (Length octets)  |
    /// +-------------------------------+
    /// ```
    LiteralWithIndexing,

    /// Literal Header Field without Indexing
    ///
    /// A literal header field without indexing representation results in
    /// appending a header field to the decoded header list without altering the
    /// dynamic table.
    ///
    /// # Header encoding
    ///
    /// ```text
    ///   0   1   2   3   4   5   6   7
    /// +---+---+---+---+---+---+---+---+
    /// | 0 | 0 | 0 | 0 |  Index (4+)   |
    /// +---+---+-----------------------+
    /// | H |     Value Length (7+)     |
    /// +---+---------------------------+
    /// | Value String (Length octets)  |
    /// +-------------------------------+
    /// ```
    LiteralWithoutIndexing,

    /// Literal Header Field Never Indexed
    ///
    /// A literal header field never-indexed representation results in appending
    /// a header field to the decoded header list without altering the dynamic
    /// table. Intermediaries MUST use the same representation for encoding this
    /// header field.
    ///
    /// ```text
    ///   0   1   2   3   4   5   6   7
    /// +---+---+---+---+---+---+---+---+
    /// | 0 | 0 | 0 | 1 |  Index (4+)   |
    /// +---+---+-----------------------+
    /// | H |     Value Length (7+)     |
    /// +---+---------------------------+
    /// | Value String (Length octets)  |
    /// +-------------------------------+
    /// ```
    LiteralNeverIndexed,

    /// Dynamic Table Size Update
    ///
    /// A dynamic table size update signals a change to the size of the dynamic
    /// table.
    ///
    /// # Header encoding
    ///
    /// ```text
    ///   0   1   2   3   4   5   6   7
    /// +---+---+---+---+---+---+---+---+
    /// | 0 | 0 | 1 |   Max size (5+)   |
    /// +---+---------------------------+
    /// ```
    SizeUpdate,
}

#[derive(Debug)]
struct Table {
    entries: VecDeque<Header>,
    size: usize,
    max_size: usize,
}

struct StringMarker {
    offset: usize,
    len: usize,
    string: Option<Bytes>,
}

// ===== impl Decoder =====

impl Decoder {
    /// Creates a new `Decoder` with all settings set to default values.
    pub fn new(size: usize) -> Decoder {
        Decoder {
            max_size_update: None,
            last_max_update: size,
            table: Table::new(size),
            buffer: BytesMut::with_capacity(4096),
        }
    }

    /// Queues a potential size update
    #[allow(dead_code)]
    pub fn queue_size_update(&mut self, size: usize) {
        let size = match self.max_size_update {
            Some(v) => cmp::max(v, size),
            None => size,
        };

        self.max_size_update = Some(size);
    }

    /// Decodes the headers found in the given buffer.
    pub fn decode<F>(
        &mut self,
        src: &mut Cursor<&mut BytesMut>,
        mut f: F,
    ) -> Result<(), DecoderError>
    where
        F: FnMut(Header) -> ControlFlow<()>,
    {
        use self::Representation::*;

        let mut can_resize = true;

        if let Some(size) = self.max_size_update.take() {
            self.last_max_update = size;
        }

        let span = tracing::trace_span!("hpack::decode");
        let _e = span.enter();

        tracing::trace!("decode");

        while let Some(ty) = peek_u8(src) {
            // At this point we are always at the beginning of the next block
            // within the HPACK data. The type of the block can always be
            // determined from the first byte.
            match Representation::load(ty)? {
                Indexed => {
                    tracing::trace!(rem = src.remaining(), kind = %"Indexed");
                    can_resize = false;
                    let entry = self.decode_indexed(src)?;
                    consume(src);
                    if f(entry).is_break() {
                        break;
                    }
                }
                LiteralWithIndexing => {
                    tracing::trace!(rem = src.remaining(), kind = %"LiteralWithIndexing");
                    can_resize = false;
                    let entry = self.decode_literal(src, LiteralWithIndexing)?;

                    // Insert the header into the table
                    self.table.insert(entry.clone());
                    consume(src);

                    if f(entry).is_break() {
                        break;
                    }
                }
                LiteralWithoutIndexing => {
                    tracing::trace!(rem = src.remaining(), kind = %"LiteralWithoutIndexing");
                    can_resize = false;
                    let entry = self.decode_literal(src, LiteralWithoutIndexing)?;
                    consume(src);
                    if f(entry).is_break() {
                        break;
                    }
                }
                LiteralNeverIndexed => {
                    tracing::trace!(rem = src.remaining(), kind = %"LiteralNeverIndexed");
                    can_resize = false;
                    let entry = self.decode_literal(src, LiteralNeverIndexed)?;
                    consume(src);

                    // TODO: Track that this should never be indexed

                    if f(entry).is_break() {
                        break;
                    }
                }
                SizeUpdate => {
                    tracing::trace!(rem = src.remaining(), kind = %"SizeUpdate");
                    if !can_resize {
                        return Err(DecoderError::InvalidMaxDynamicSize);
                    }

                    // Handle the dynamic table size update
                    self.process_size_update(src)?;
                    consume(src);
                }
            }
        }

        Ok(())
    }

    fn process_size_update(&mut self, buf: &mut Cursor<&mut BytesMut>) -> Result<(), DecoderError> {
        let new_size = decode_int(buf, Representation::SizeUpdate.prefix_bits())?;

        if new_size > self.last_max_update {
            return Err(DecoderError::InvalidMaxDynamicSize);
        }

        tracing::debug!(
            from = self.table.size(),
            to = new_size,
            "Decoder changed max table size"
        );

        self.table.set_max_size(new_size);

        Ok(())
    }

    fn decode_indexed(&self, buf: &mut Cursor<&mut BytesMut>) -> Result<Header, DecoderError> {
        let index = decode_int(buf, Representation::Indexed.prefix_bits())?;
        self.table.get(index)
    }

    fn decode_literal(
        &mut self,
        buf: &mut Cursor<&mut BytesMut>,
        representation: Representation,
    ) -> Result<Header, DecoderError> {
        // Extract the table index for the name, or 0 if not indexed
        let table_idx = decode_int(buf, representation.prefix_bits())?;

        // First, read the header name
        if table_idx == 0 {
            let old_pos = buf.position();
            let name_marker = self.try_decode_string(buf)?;
            let value_marker = self.try_decode_string(buf)?;
            buf.set_position(old_pos);
            // Read the name as a literal
            let name = name_marker.consume(buf);
            let value = value_marker.consume(buf);
            Header::new(name, value)
        } else {
            let e = self.table.get(table_idx)?;
            let value = self.decode_string(buf)?;

            e.name().into_entry(value)
        }
    }

    fn try_decode_string(
        &mut self,
        buf: &mut Cursor<&mut BytesMut>,
    ) -> Result<StringMarker, DecoderError> {
        let old_pos = buf.position();
        const HUFF_FLAG: u8 = 0b1000_0000;

        // The first bit in the first byte contains the huffman encoded flag.
        let huff = match peek_u8(buf) {
            Some(hdr) => (hdr & HUFF_FLAG) == HUFF_FLAG,
            None => return Err(DecoderError::NeedMore(NeedMore::UnexpectedEndOfStream)),
        };

        // Decode the string length using 7 bit prefix
        let len = decode_int(buf, 7)?;

        if len > buf.remaining() {
            tracing::trace!(len, remaining = buf.remaining(), "decode_string underflow",);
            return Err(DecoderError::NeedMore(NeedMore::StringUnderflow));
        }

        let offset = (buf.position() - old_pos) as usize;
        if huff {
            let ret = {
                let raw = &buf.chunk()[..len];
                huffman::decode(raw, &mut self.buffer).map(|buf| StringMarker {
                    offset,
                    len,
                    string: Some(BytesMut::freeze(buf)),
                })
            };

            buf.advance(len);
            ret
        } else {
            buf.advance(len);
            Ok(StringMarker {
                offset,
                len,
                string: None,
            })
        }
    }

    fn decode_string(&mut self, buf: &mut Cursor<&mut BytesMut>) -> Result<Bytes, DecoderError> {
        let old_pos = buf.position();
        let marker = self.try_decode_string(buf)?;
        buf.set_position(old_pos);
        Ok(marker.consume(buf))
    }
}

impl Default for Decoder {
    fn default() -> Decoder {
        Decoder::new(4096)
    }
}

// ===== impl Representation =====

impl Representation {
    pub(crate) fn prefix_bits(self) -> u8 {
        match self {
            Self::Indexed => 7,
            Self::LiteralWithIndexing => 6,
            Self::SizeUpdate => 5,
            Self::LiteralWithoutIndexing | Self::LiteralNeverIndexed => 4,
        }
    }

    pub(crate) fn load(byte: u8) -> Result<Representation, DecoderError> {
        const INDEXED: u8 = 0b1000_0000;
        const LITERAL_WITH_INDEXING: u8 = 0b0100_0000;
        const LITERAL_WITHOUT_INDEXING: u8 = 0b1111_0000;
        const LITERAL_NEVER_INDEXED: u8 = 0b0001_0000;
        const SIZE_UPDATE_MASK: u8 = 0b1110_0000;
        const SIZE_UPDATE: u8 = 0b0010_0000;

        // TODO: What did I even write here?

        if byte & INDEXED == INDEXED {
            Ok(Representation::Indexed)
        } else if byte & LITERAL_WITH_INDEXING == LITERAL_WITH_INDEXING {
            Ok(Representation::LiteralWithIndexing)
        } else if byte & LITERAL_WITHOUT_INDEXING == 0 {
            Ok(Representation::LiteralWithoutIndexing)
        } else if byte & LITERAL_WITHOUT_INDEXING == LITERAL_NEVER_INDEXED {
            Ok(Representation::LiteralNeverIndexed)
        } else if byte & SIZE_UPDATE_MASK == SIZE_UPDATE {
            Ok(Representation::SizeUpdate)
        } else {
            Err(DecoderError::InvalidRepresentation)
        }
    }
}

#[derive(Debug)]
pub(crate) struct IntegerDecoder(IntegerState);

#[derive(Debug)]
enum IntegerState {
    Prefix(u8),
    Continuation { value: usize, shift: u8 },
    Complete(usize),
    Overflow,
}

#[derive(Debug)]
pub(crate) struct IntegerOverflow;

impl IntegerDecoder {
    pub(crate) fn new(prefix_size: u8) -> Option<Self> {
        if !(1..=8).contains(&prefix_size) {
            return None;
        }
        Some(Self(IntegerState::Prefix(u8::MAX >> (8 - prefix_size))))
    }

    pub(crate) fn value(&self) -> Result<Option<usize>, IntegerOverflow> {
        match self.0 {
            IntegerState::Prefix(_) | IntegerState::Continuation { .. } => Ok(None),
            IntegerState::Complete(value) => Ok(Some(value)),
            IntegerState::Overflow => Err(IntegerOverflow),
        }
    }

    pub(crate) fn push(&mut self, octet: u8) -> Result<Option<usize>, IntegerOverflow> {
        self.0 = match self.0 {
            IntegerState::Prefix(mask) => {
                let value = usize::from(octet & mask);
                if value < usize::from(mask) {
                    IntegerState::Complete(value)
                } else {
                    IntegerState::Continuation { value, shift: 0 }
                }
            }
            IntegerState::Continuation { value, shift } => {
                let value = value + (usize::from(octet & 0x7f) << shift);
                if octet & 0x80 == 0 {
                    IntegerState::Complete(value)
                } else if shift == 21 {
                    // Four continuation octets fit in the original five-octet
                    // limit. The fourth must terminate, even at end of input.
                    IntegerState::Overflow
                } else {
                    IntegerState::Continuation {
                        value,
                        shift: shift + 7,
                    }
                }
            }
            IntegerState::Complete(_) | IntegerState::Overflow => return self.value(),
        };
        self.value()
    }
}

fn decode_int<B: Buf>(buf: &mut B, prefix_size: u8) -> Result<usize, DecoderError> {
    let mut decoder = IntegerDecoder::new(prefix_size).ok_or(DecoderError::InvalidIntegerPrefix)?;
    while buf.has_remaining() {
        let value = decoder
            .push(buf.get_u8())
            .map_err(|_| DecoderError::IntegerOverflow)?;
        if let Some(value) = value {
            return Ok(value);
        }
    }
    Err(DecoderError::NeedMore(NeedMore::IntegerUnderflow))
}

fn peek_u8<B: Buf>(buf: &B) -> Option<u8> {
    if buf.has_remaining() {
        Some(buf.chunk()[0])
    } else {
        None
    }
}

fn take(buf: &mut Cursor<&mut BytesMut>, n: usize) -> Bytes {
    let pos = buf.position() as usize;
    let mut head = buf.get_mut().split_to(pos + n);
    buf.set_position(0);
    head.advance(pos);
    head.freeze()
}

impl StringMarker {
    fn consume(self, buf: &mut Cursor<&mut BytesMut>) -> Bytes {
        buf.advance(self.offset);
        match self.string {
            Some(string) => {
                buf.advance(self.len);
                string
            }
            None => take(buf, self.len),
        }
    }
}

fn consume(buf: &mut Cursor<&mut BytesMut>) {
    // remove bytes from the internal BytesMut when they have been successfully
    // decoded. This is a more permanent cursor position, which will be
    // used to resume if decoding was only partial.
    take(buf, 0);
}

// ===== impl Table =====

impl Table {
    fn new(max_size: usize) -> Table {
        Table {
            entries: VecDeque::new(),
            size: 0,
            max_size,
        }
    }

    fn size(&self) -> usize {
        self.size
    }

    /// Returns the entry located at the given index.
    ///
    /// The table is 1-indexed and constructed in such a way that the first
    /// entries belong to the static table, followed by entries in the dynamic
    /// table. They are merged into a single index address space, though.
    ///
    /// This is according to the [HPACK spec, section 2.3.3.]
    /// (http://http2.github.io/http2-spec/compression.html#index.address.space)
    pub fn get(&self, index: usize) -> Result<Header, DecoderError> {
        require_table_index(index)?;

        if let Some(entry) = static_header(index) {
            return Ok(entry);
        }

        // Convert the index for lookup in the entries structure.
        match self.entries.get(index - FIRST_DYNAMIC_INDEX) {
            Some(e) => Ok(e.clone()),
            None => Err(DecoderError::InvalidTableIndex),
        }
    }

    fn insert(&mut self, entry: Header) {
        let len = entry.len();

        self.reserve(len);

        if self.size + len <= self.max_size {
            self.size += len;

            // Track the entry
            self.entries.push_front(entry);
        }
    }

    fn set_max_size(&mut self, size: usize) {
        self.max_size = size;
        // Make the table size fit within the new constraints.
        self.consolidate();
    }

    fn reserve(&mut self, size: usize) {
        while self.size + size > self.max_size {
            match self.entries.pop_back() {
                Some(last) => {
                    self.size -= last.len();
                }
                None => return,
            }
        }
    }

    fn consolidate(&mut self) {
        while self.size > self.max_size {
            {
                let last = match self.entries.back() {
                    Some(x) => x,
                    None => {
                        // Can never happen as the size of the table must reach
                        // 0 by the time we've exhausted all elements.
                        panic!("Size of table != 0, but no headers left!");
                    }
                };

                self.size -= last.len();
            }

            self.entries.pop_back();
        }
    }
}

// ===== impl DecoderError =====

impl From<Utf8Error> for DecoderError {
    fn from(_: Utf8Error) -> DecoderError {
        // TODO: Better error?
        DecoderError::InvalidUtf8
    }
}

impl From<header::InvalidHeaderValue> for DecoderError {
    fn from(_: header::InvalidHeaderValue) -> DecoderError {
        // TODO: Better error?
        DecoderError::InvalidUtf8
    }
}

impl From<header::InvalidHeaderName> for DecoderError {
    fn from(_: header::InvalidHeaderName) -> DecoderError {
        // TODO: Better error
        DecoderError::InvalidUtf8
    }
}

impl From<method::InvalidMethod> for DecoderError {
    fn from(_: method::InvalidMethod) -> DecoderError {
        // TODO: Better error
        DecoderError::InvalidUtf8
    }
}

impl From<status::InvalidStatusCode> for DecoderError {
    fn from(_: status::InvalidStatusCode) -> DecoderError {
        // TODO: Better error
        DecoderError::InvalidUtf8
    }
}

impl From<DecoderError> for frame::Error {
    fn from(src: DecoderError) -> Self {
        frame::Error::Hpack(src)
    }
}

const STATIC_TABLE_LEN: usize = 61;
pub(crate) const FIRST_DYNAMIC_INDEX: usize = STATIC_TABLE_LEN + 1;

pub(crate) fn require_table_index(index: usize) -> Result<(), DecoderError> {
    if index == 0 {
        return Err(DecoderError::InvalidTableIndex);
    }
    Ok(())
}

pub(crate) fn static_header(index: usize) -> Option<Header> {
    (1..=STATIC_TABLE_LEN).contains(&index).then(|| get_static(index))
}

/// Get an entry from the static table
fn get_static(idx: usize) -> Header {
    use http::header::HeaderValue;

    match idx {
        1 => Header::Authority(BytesStr::from_static("")),
        2 => Header::Method(Method::GET),
        3 => Header::Method(Method::POST),
        4 => Header::Path(BytesStr::from_static("/")),
        5 => Header::Path(BytesStr::from_static("/index.html")),
        6 => Header::Scheme(BytesStr::from_static("http")),
        7 => Header::Scheme(BytesStr::from_static("https")),
        8 => Header::Status(StatusCode::OK),
        9 => Header::Status(StatusCode::NO_CONTENT),
        10 => Header::Status(StatusCode::PARTIAL_CONTENT),
        11 => Header::Status(StatusCode::NOT_MODIFIED),
        12 => Header::Status(StatusCode::BAD_REQUEST),
        13 => Header::Status(StatusCode::NOT_FOUND),
        14 => Header::Status(StatusCode::INTERNAL_SERVER_ERROR),
        15 => Header::Field {
            name: header::ACCEPT_CHARSET,
            value: HeaderValue::from_static(""),
        },
        16 => Header::Field {
            name: header::ACCEPT_ENCODING,
            value: HeaderValue::from_static("gzip, deflate"),
        },
        17 => Header::Field {
            name: header::ACCEPT_LANGUAGE,
            value: HeaderValue::from_static(""),
        },
        18 => Header::Field {
            name: header::ACCEPT_RANGES,
            value: HeaderValue::from_static(""),
        },
        19 => Header::Field {
            name: header::ACCEPT,
            value: HeaderValue::from_static(""),
        },
        20 => Header::Field {
            name: header::ACCESS_CONTROL_ALLOW_ORIGIN,
            value: HeaderValue::from_static(""),
        },
        21 => Header::Field {
            name: header::AGE,
            value: HeaderValue::from_static(""),
        },
        22 => Header::Field {
            name: header::ALLOW,
            value: HeaderValue::from_static(""),
        },
        23 => Header::Field {
            name: header::AUTHORIZATION,
            value: HeaderValue::from_static(""),
        },
        24 => Header::Field {
            name: header::CACHE_CONTROL,
            value: HeaderValue::from_static(""),
        },
        25 => Header::Field {
            name: header::CONTENT_DISPOSITION,
            value: HeaderValue::from_static(""),
        },
        26 => Header::Field {
            name: header::CONTENT_ENCODING,
            value: HeaderValue::from_static(""),
        },
        27 => Header::Field {
            name: header::CONTENT_LANGUAGE,
            value: HeaderValue::from_static(""),
        },
        28 => Header::Field {
            name: header::CONTENT_LENGTH,
            value: HeaderValue::from_static(""),
        },
        29 => Header::Field {
            name: header::CONTENT_LOCATION,
            value: HeaderValue::from_static(""),
        },
        30 => Header::Field {
            name: header::CONTENT_RANGE,
            value: HeaderValue::from_static(""),
        },
        31 => Header::Field {
            name: header::CONTENT_TYPE,
            value: HeaderValue::from_static(""),
        },
        32 => Header::Field {
            name: header::COOKIE,
            value: HeaderValue::from_static(""),
        },
        33 => Header::Field {
            name: header::DATE,
            value: HeaderValue::from_static(""),
        },
        34 => Header::Field {
            name: header::ETAG,
            value: HeaderValue::from_static(""),
        },
        35 => Header::Field {
            name: header::EXPECT,
            value: HeaderValue::from_static(""),
        },
        36 => Header::Field {
            name: header::EXPIRES,
            value: HeaderValue::from_static(""),
        },
        37 => Header::Field {
            name: header::FROM,
            value: HeaderValue::from_static(""),
        },
        38 => Header::Field {
            name: header::HOST,
            value: HeaderValue::from_static(""),
        },
        39 => Header::Field {
            name: header::IF_MATCH,
            value: HeaderValue::from_static(""),
        },
        40 => Header::Field {
            name: header::IF_MODIFIED_SINCE,
            value: HeaderValue::from_static(""),
        },
        41 => Header::Field {
            name: header::IF_NONE_MATCH,
            value: HeaderValue::from_static(""),
        },
        42 => Header::Field {
            name: header::IF_RANGE,
            value: HeaderValue::from_static(""),
        },
        43 => Header::Field {
            name: header::IF_UNMODIFIED_SINCE,
            value: HeaderValue::from_static(""),
        },
        44 => Header::Field {
            name: header::LAST_MODIFIED,
            value: HeaderValue::from_static(""),
        },
        45 => Header::Field {
            name: header::LINK,
            value: HeaderValue::from_static(""),
        },
        46 => Header::Field {
            name: header::LOCATION,
            value: HeaderValue::from_static(""),
        },
        47 => Header::Field {
            name: header::MAX_FORWARDS,
            value: HeaderValue::from_static(""),
        },
        48 => Header::Field {
            name: header::PROXY_AUTHENTICATE,
            value: HeaderValue::from_static(""),
        },
        49 => Header::Field {
            name: header::PROXY_AUTHORIZATION,
            value: HeaderValue::from_static(""),
        },
        50 => Header::Field {
            name: header::RANGE,
            value: HeaderValue::from_static(""),
        },
        51 => Header::Field {
            name: header::REFERER,
            value: HeaderValue::from_static(""),
        },
        52 => Header::Field {
            name: header::REFRESH,
            value: HeaderValue::from_static(""),
        },
        53 => Header::Field {
            name: header::RETRY_AFTER,
            value: HeaderValue::from_static(""),
        },
        54 => Header::Field {
            name: header::SERVER,
            value: HeaderValue::from_static(""),
        },
        55 => Header::Field {
            name: header::SET_COOKIE,
            value: HeaderValue::from_static(""),
        },
        56 => Header::Field {
            name: header::STRICT_TRANSPORT_SECURITY,
            value: HeaderValue::from_static(""),
        },
        57 => Header::Field {
            name: header::TRANSFER_ENCODING,
            value: HeaderValue::from_static(""),
        },
        58 => Header::Field {
            name: header::USER_AGENT,
            value: HeaderValue::from_static(""),
        },
        59 => Header::Field {
            name: header::VARY,
            value: HeaderValue::from_static(""),
        },
        60 => Header::Field {
            name: header::VIA,
            value: HeaderValue::from_static(""),
        },
        61 => Header::Field {
            name: header::WWW_AUTHENTICATE,
            value: HeaderValue::from_static(""),
        },
        _ => unreachable!(),
    }
}

#[cfg(test)]
mod test {
    use super::*;
    use crate::unbuffered::{
        with_hpack_static_field, HpackDynamicTable, HpackHeadDecoder, HpackHeadError,
        HpackInteger, HpackIntegerError, HpackTableError, HPACK_DYNAMIC_TABLE_BYTES,
    };

    #[test]
    fn test_peek_u8() {
        let b = 0xff;
        let mut buf = Cursor::new(vec![b]);
        assert_eq!(peek_u8(&buf), Some(b));
        assert_eq!(buf.get_u8(), b);
        assert_eq!(peek_u8(&buf), None);
    }

    #[test]
    fn test_decode_string_empty() {
        let mut de = Decoder::new(0);
        let mut buf = BytesMut::new();
        let err = de.decode_string(&mut Cursor::new(&mut buf)).unwrap_err();
        assert_eq!(err, DecoderError::NeedMore(NeedMore::UnexpectedEndOfStream));
    }

    #[test]
    fn test_decode_empty() {
        let mut de = Decoder::new(0);
        let mut buf = BytesMut::new();
        de.decode(&mut Cursor::new(&mut buf), |_| ControlFlow::Continue(()))
            .unwrap();
    }

    #[test]
    fn test_decode_indexed_larger_than_table() {
        let mut de = Decoder::new(0);

        let mut buf = BytesMut::new();
        buf.extend([0b01000000, 0x80 | 2]);
        buf.extend(huff_encode(b"foo"));
        buf.extend([0x80 | 3]);
        buf.extend(huff_encode(b"bar"));

        let mut res = vec![];
        de.decode(&mut Cursor::new(&mut buf), |h| {
            res.push(h);
            ControlFlow::Continue(())
        })
        .unwrap();

        assert_eq!(res.len(), 1);
        assert_eq!(de.table.size(), 0);

        match res[0] {
            Header::Field {
                ref name,
                ref value,
            } => {
                assert_eq!(name, "foo");
                assert_eq!(value, "bar");
            }
            _ => panic!(),
        }
    }

    fn huff_encode(src: &[u8]) -> BytesMut {
        let mut buf = BytesMut::new();
        huffman::encode(src, &mut buf);
        buf
    }

    #[test]
    fn test_decode_continuation_header_with_non_huff_encoded_name() {
        let mut de = Decoder::new(0);
        let value = huff_encode(b"bar");
        let mut buf = BytesMut::new();
        // header name is non_huff encoded
        buf.extend([0b01000000, 3]);
        buf.extend(b"foo");
        // header value is partial
        buf.extend([0x80 | 3]);
        buf.extend(&value[0..1]);

        let mut res = vec![];
        let e = de
            .decode(&mut Cursor::new(&mut buf), |h| {
                res.push(h);
                ControlFlow::Continue(())
            })
            .unwrap_err();
        // decode error because the header value is partial
        assert_eq!(e, DecoderError::NeedMore(NeedMore::StringUnderflow));

        // extend buf with the remaining header value
        buf.extend(&value[1..]);
        de.decode(&mut Cursor::new(&mut buf), |h| {
            res.push(h);
            ControlFlow::Continue(())
        })
        .unwrap();

        assert_eq!(res.len(), 1);
        assert_eq!(de.table.size(), 0);

        match res[0] {
            Header::Field {
                ref name,
                ref value,
            } => {
                assert_eq!(name, "foo");
                assert_eq!(value, "bar");
            }
            _ => panic!(),
        }
    }

    #[test]
    fn borrowed_integer_keeps_native_bounds_errors_and_suffixes() {
        use HpackIntegerError::{Incomplete, InvalidPrefix, Overflow};

        type Case = (u8, &'static [u8], usize, Result<usize, HpackIntegerError>);
        let cases: &[Case] = &[
            (0, &[], 0, Err(InvalidPrefix)),
            (9, &[0x23], 0, Err(InvalidPrefix)),
            (255, &[0x23], 0, Err(InvalidPrefix)),
            (1, &[0x81, 0x00, 0xaa], 2, Ok(1)),
            (2, &[0x82, 0xaa], 1, Ok(2)),
            (3, &[0x84, 0xaa], 1, Ok(4)),
            (4, &[0xf8, 0xaa], 1, Ok(8)),
            (5, &[0xf0, 0xaa], 1, Ok(16)),
            (6, &[0xe0, 0xaa], 1, Ok(32)),
            (7, &[], 0, Err(Incomplete)),
            (7, &[0x81, 0xaa], 1, Ok(1)),
            (7, &[0xff], 1, Err(Incomplete)),
            (7, &[0xff, 0x80, 0x80, 0x80], 4, Err(Incomplete)),
            (7, &[0xff, 0x80, 0x01, 0xaa], 3, Ok(255)),
            (8, &[0xff, 0x7f], 2, Ok(382)),
            (8, &[0xff, 0x80, 0x80, 0x80, 0x00, 0xaa], 5, Ok(255)),
            (8, &[0xff, 0xff, 0xff, 0xff, 0x7f, 0xaa], 5, Ok(268_435_710)),
            (8, &[0xff, 0x80, 0x80, 0x80, 0x80], 5, Err(Overflow)),
            (8, &[0xff, 0x80, 0x80, 0x80, 0x80, 0x00], 5, Err(Overflow)),
        ];
        for &(prefix, wire, consumed, expected) in cases {
            let mut cursor = Cursor::new(wire);
            let native = decode_int(&mut cursor, prefix);
            ::core::assert_eq!(cursor.position(), consumed as u64);
            ::core::assert_eq!(
                native,
                expected.map_err(|error| match error {
                    InvalidPrefix => DecoderError::InvalidIntegerPrefix,
                    Overflow => DecoderError::IntegerOverflow,
                    Incomplete => DecoderError::NeedMore(NeedMore::IntegerUnderflow),
                })
            );

            for split in 0..=wire.len() {
                let mut decoder = match HpackInteger::new(prefix) {
                    Ok(decoder) => decoder,
                    Err(error) => {
                        ::core::assert_eq!(expected, Err(error));
                        continue;
                    }
                };
                let fed = decoder.feed(&wire[..split]).and_then(|(first, value)| {
                    if value.is_some() {
                        Ok((first, value))
                    } else {
                        decoder
                            .feed(&wire[split..])
                            .map(|(rest, value)| (first + rest, value))
                    }
                });

                if expected == Err(Overflow) {
                    ::core::assert_eq!(fed, Err(Overflow));
                    ::core::assert_eq!(decoder.feed(&[]), Err(Overflow));
                    ::core::assert_eq!(decoder.feed(&[0x00]), Err(Overflow));
                } else {
                    ::core::assert_eq!(fed, Ok((consumed, expected.ok())));
                    if let Ok(value) = expected {
                        ::core::assert_eq!(decoder.feed(&[0xaa]), Ok((0, Some(value))));
                    }
                }
                ::core::assert_eq!(decoder.finish(), expected);
            }
        }
    }

    #[test]
    fn borrowed_head_classifies_every_first_octet_and_leaves_the_suffix() {
        use Representation::*;

        for first in 0..=u8::MAX {
            let (kind, mask) = match first {
                0x00..=0x0f => (LiteralWithoutIndexing, 0x0f),
                0x10..=0x1f => (LiteralNeverIndexed, 0x0f),
                0x20..=0x3f => (SizeUpdate, 0x1f),
                0x40..=0x7f => (LiteralWithIndexing, 0x3f),
                _ => (Indexed, 0x7f),
            };
            let mut decoder = HpackHeadDecoder::new(first).unwrap();
            ::core::assert_eq!(decoder.representation(), kind);
            let argument = first & mask;
            if first == 0x80 {
                ::core::assert_eq!(decoder.feed(&[0xaa]), Err(HpackHeadError::InvalidIndex));
                ::core::assert_eq!(decoder.feed(&[]), Err(HpackHeadError::InvalidIndex));
                ::core::assert_eq!(decoder.finish(), Err(HpackHeadError::InvalidIndex));
                continue;
            }

            let (rest, used): (&[u8], usize) = if argument == mask {
                (&[0, 0xaa], 1)
            } else {
                (&[0xaa], 0)
            };
            let (consumed, head) = decoder.feed(rest).unwrap();
            ::core::assert_eq!(consumed, used);
            ::core::assert_eq!(&rest[consumed..], &[0xaa]);
            let head = head.unwrap();
            ::core::assert_eq!(head.representation(), kind);
            ::core::assert_eq!(head.argument(), usize::from(argument));
            ::core::assert_eq!(decoder.finish(), Ok(head));
        }
    }

    #[test]
    fn borrowed_head_reports_size_update_before_its_invalid_integer() {
        let mut native = BytesMut::from(&[0x82, 0x3f, 0x80, 0x80, 0x80, 0x80][..]);
        let result =
            Decoder::new(4096).decode(&mut Cursor::new(&mut native), |_| ControlFlow::Continue(()));
        ::core::assert_eq!(result, Err(DecoderError::InvalidMaxDynamicSize));

        let mut head = HpackHeadDecoder::new(0x3f).unwrap();
        ::core::assert_eq!(head.representation(), Representation::SizeUpdate);
        ::core::assert_eq!(head.feed(&[0x80; 3]), Ok((3, None)));
        let overflow = HpackHeadError::Integer(HpackIntegerError::Overflow);
        ::core::assert_eq!(head.feed(&[0x80, 0]), Err(overflow));
        ::core::assert_eq!(head.feed(&[0]), Err(overflow));
        ::core::assert_eq!(head.finish(), Err(overflow));
        ::core::assert_eq!(
            HpackHeadDecoder::new(0x3f).unwrap().finish(),
            Err(HpackHeadError::Integer(HpackIntegerError::Incomplete))
        );

        let mut zero = BytesMut::from(&[0x80, 0x82][..]);
        let result =
            Decoder::new(4096).decode(&mut Cursor::new(&mut zero), |_| ControlFlow::Continue(()));
        ::core::assert_eq!(result, Err(DecoderError::InvalidTableIndex));
    }

    #[test]
    fn borrowed_static_fields_match_the_original_table() {
        let table = Table::new(0);
        for index in 1..=61 {
            let expected = table.get(index).unwrap();
            let visited = with_hpack_static_field(index, |name, value| {
                ::core::assert_eq!(name, expected.name().as_slice());
                ::core::assert_eq!(value, expected.value_slice());
                index
            });
            ::core::assert_eq!(visited, Some(index));
        }
        for index in [0, 62, usize::MAX] {
            ::core::assert_eq!(
                table.get(index).unwrap_err(),
                DecoderError::InvalidTableIndex
            );
            ::core::assert_eq!(with_hpack_static_field(index, |_, _| false), None);
        }
        ::core::assert_eq!(
            with_hpack_static_field(2, |name, value| name == b":method" && value == b"GET"),
            Some(true)
        );
    }

    fn assert_dynamic_fields<B: std::ops::DerefMut<Target = [u8]>>(
        original: &Table,
        retained: &HpackDynamicTable<B>,
    ) {
        for index in FIRST_DYNAMIC_INDEX..=FIRST_DYNAMIC_INDEX + original.entries.len() {
            match original.get(index) {
                Ok(field) => {
                    let (name, value) = retained.get(index).unwrap();
                    ::core::assert_eq!(name, field.name().as_slice());
                    ::core::assert_eq!(value, field.value_slice());
                }
                Err(error) => {
                    ::core::assert_eq!(error, DecoderError::InvalidTableIndex);
                    ::core::assert_eq!(retained.get(index), Err(HpackTableError::InvalidIndex));
                }
            }
        }
    }

    #[test]
    fn retained_dynamic_table_matches_native_reuse_eviction_and_resize() {
        let mut backing = [0; HPACK_DYNAMIC_TABLE_BYTES];
        let mut retained = HpackDynamicTable::new(&mut backing[..]).unwrap();
        let mut original = Table::new(100);
        retained.resize(100).unwrap();
        {
            let mut block = retained.begin_block().unwrap();
            for (name, value) in [
                (b"x-old".as_slice(), b"first".as_slice()),
                (b"x-recent".as_slice(), b"later".as_slice()),
            ] {
                block.begin_literal().unwrap();
                for byte in name {
                    block.name(std::slice::from_ref(byte)).unwrap();
                }
                block.value(value).unwrap();
                block.finish_validated().unwrap();
                original.insert(
                    Header::new(Bytes::copy_from_slice(name), Bytes::copy_from_slice(value))
                        .unwrap(),
                );
            }
            block.finish().unwrap();
        }
        assert_dynamic_fields(&original, &retained);

        // The name came from the oldest entry, which must be evicted during
        // this insertion. The retained entry must still receive the exact name.
        let name = original.get(63).unwrap();
        original.insert(
            name.name()
                .into_entry(Bytes::from_static(b"second passed"))
                .unwrap(),
        );
        {
            let mut block = retained.begin_block().unwrap();
            block.begin_indexed_name(63).unwrap();
            block.value(b"second ").unwrap();
            block.value(b"passed").unwrap();
            block.finish_validated().unwrap();
            block.finish().unwrap();
        }
        assert_dynamic_fields(&original, &retained);

        for capacity in [50, 100, 0, HPACK_DYNAMIC_TABLE_BYTES] {
            retained.resize(capacity).unwrap();
            original.set_max_size(capacity);
            assert_dynamic_fields(&original, &retained);
        }
        ::core::assert_eq!(
            retained.resize(HPACK_DYNAMIC_TABLE_BYTES + 1),
            Err(HpackTableError::Capacity)
        );
    }

    #[test]
    fn retained_dynamic_table_owns_exact_backing_and_discards_oversized_entries() {
        let backing: Box<[u8]> = Box::new([0; HPACK_DYNAMIC_TABLE_BYTES]);
        let address = backing.as_ptr();
        let mut retained = HpackDynamicTable::new(backing).unwrap();
        let mut original = Table::new(HPACK_DYNAMIC_TABLE_BYTES);
        let value = [b'v'; HPACK_DYNAMIC_TABLE_BYTES - 33];
        {
            let mut block = retained.begin_block().unwrap();
            block.begin_literal().unwrap();
            block.name(b"x").unwrap();
            block.value(&value).unwrap();
            block.finish_validated().unwrap();
            ::core::assert_eq!(
                block.get(62).unwrap().0.as_ptr(),
                address.wrapping_add(32)
            );
            block.finish().unwrap();
        }
        original.insert(
            Header::new(Bytes::from_static(b"x"), Bytes::copy_from_slice(&value)).unwrap(),
        );
        assert_dynamic_fields(&original, &retained);
        {
            let mut block = retained.begin_block().unwrap();
            block.begin_literal().unwrap();
            block.name(b"x").unwrap();
            block.value(&value).unwrap();
            block.value(b"v").unwrap();
            block.finish_validated().unwrap();
            block.finish().unwrap();
        }
        let oversized = [b'v'; HPACK_DYNAMIC_TABLE_BYTES - 32];
        original.insert(
            Header::new(Bytes::from_static(b"x"), Bytes::copy_from_slice(&oversized)).unwrap(),
        );
        assert_dynamic_fields(&original, &retained);
    }

    #[test]
    fn retained_dynamic_table_outlives_application_refusal_but_rejects_abandoned_field() {
        let mut backing = [0; HPACK_DYNAMIC_TABLE_BYTES];
        let mut retained = HpackDynamicTable::new(&mut backing[..]).unwrap();
        let mut original = Decoder::new(HPACK_DYNAMIC_TABLE_BYTES);
        let mut wire = BytesMut::from(&b"\x40\x0aconnection\x05close"[..]);
        original
            .decode(&mut Cursor::new(&mut wire), |field| {
                // This valid HPACK field is forbidden by HTTP/2 request semantics.
                ::core::assert_eq!(field.name().as_slice(), b"connection");
                ControlFlow::Continue(())
            })
            .unwrap();
        {
            let mut block = retained.begin_block().unwrap();
            block.begin_literal().unwrap();
            block.name(b"connection").unwrap();
            block.value(b"close").unwrap();
            block.finish_validated().unwrap();
            block.finish().unwrap();
        }
        assert_dynamic_fields(&original.table, &retained);
        {
            let block = retained.begin_block().unwrap();
            let mut index = BytesMut::from(&[0xbe][..]);
            original
                .decode(&mut Cursor::new(&mut index), |field| {
                    ::core::assert_eq!(
                        block.get(62),
                        Ok((field.name().as_slice(), field.value_slice()))
                    );
                    ControlFlow::Continue(())
                })
                .unwrap();
            block.finish().unwrap();
        }

        {
            let mut partial = retained.begin_block().unwrap();
            partial.resize(60).unwrap();
            partial.begin_literal().unwrap();
            partial.name(b"x-second").unwrap();
            partial.value(b"corrupt").unwrap();
            // A compression failure prevents committing this staged field.
        }
        ::core::assert_eq!(retained.get(62), Err(HpackTableError::Unusable));
        ::core::assert_eq!(retained.resize(0), Err(HpackTableError::Unusable));
        ::core::assert_eq!(
            retained.begin_block().unwrap_err(),
            HpackTableError::Unusable
        );
    }

    #[test]
    fn retained_dynamic_table_rejects_short_backing_and_out_of_order_literal() {
        let mut backing = [0; HPACK_DYNAMIC_TABLE_BYTES];
        ::core::assert_eq!(
            HpackDynamicTable::new(&mut backing[1..]).unwrap_err(),
            HpackTableError::Capacity
        );
        let mut retained = HpackDynamicTable::new(&mut backing[..]).unwrap();
        {
            let mut block = retained.begin_block().unwrap();
            block.begin_literal().unwrap();
            block.name(b"x-first").unwrap();
            block.value(b"valid").unwrap();
            ::core::assert_eq!(block.name(b"late"), Err(HpackTableError::Unusable));
            ::core::assert_eq!(block.finish_validated(), Err(HpackTableError::Unusable));
            ::core::assert_eq!(block.finish(), Err(HpackTableError::Unusable));
        }
        ::core::assert_eq!(retained.get(62), Err(HpackTableError::Unusable));
    }
}
