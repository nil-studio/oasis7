//! Inspect HTTP/2 frames backed by an already admitted caller-owned transport.

use crate::frame::{self, DataHeader, Head, Kind};
pub use crate::hpack::Representation as HpackRepresentation;
use crate::hpack::{huffman, require_table_index, static_header, IntegerDecoder};
use crate::proto::{FlowControl, MAX_WINDOW_SIZE};
use std::{num::NonZeroU32, ops::Range};

// dark: #8602, caller-owned output before native coordinator integration.
mod control_output;
pub use control_output::{encode_response_head, ControlEncodeError, ControlFrame};

mod hpack_header_syntax;
pub use crate::hpack::DecoderError as HpackHeaderError;
pub use hpack_header_syntax::{
    HpackFieldSyntax, HpackHeaderSyntax, HpackNameSyntax, HpackValueSyntax,
};

mod hpack_table;
pub use hpack_table::{
    HpackDynamicTable, HpackTableBackingTransfer, HpackTableBlock, HpackTableError,
    HpackTableTransferError, HPACK_DYNAMIC_TABLE_BYTES,
};

/// Length of an HTTP/2 frame's wire header.
pub const FRAME_HEADER_BYTES: usize = frame::HEADER_LEN;

/// Failure to inspect a DATA frame using the original h2 frame rules.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DataError {
    /// The length exceeds the already advertised receive frame limit.
    FrameSize,
    /// DATA must use a nonzero stream ID.
    StreamId,
    /// The caller's complete body does not match the declared length.
    PayloadLength,
    /// The declared length and pad-length byte are inconsistent.
    Padding,
}

/// Validated DATA metadata without retaining the header, body, or padding.
#[derive(Clone, Copy, Debug)]
pub struct DataFrameHeader {
    data: DataHeader,
    length: usize,
}

impl DataFrameHeader {
    /// Encode the fixed unpadded DATA header without copying the caller's body.
    /// The caller enforces the negotiated frame limit and both send windows.
    pub fn encode_unpadded(
        stream_id: NonZeroU32,
        length: usize,
        end_stream: bool,
    ) -> Result<[u8; FRAME_HEADER_BYTES], DataError> {
        if length > 0x00ff_ffff {
            return Err(DataError::FrameSize);
        }
        if stream_id.get() > u32::from(frame::StreamId::MAX) {
            return Err(DataError::StreamId);
        }
        let mut data = frame::Data::new(stream_id.get().into(), ());
        data.set_end_stream(end_stream);
        let mut wire = [0; FRAME_HEADER_BYTES];
        data.head().encode(length, &mut &mut wire[..]);
        Ok(wire)
    }

    /// Check the exact nine-byte header. Returns None for other frame types.
    /// Apply the connection and stream state before accepting body bytes.
    pub fn read(
        wire: &[u8; FRAME_HEADER_BYTES],
        receive_frame_limit: usize,
    ) -> Result<Option<Self>, DataError> {
        let length = u32::from_be_bytes([0, wire[0], wire[1], wire[2]]) as usize;
        if length > receive_frame_limit {
            return Err(DataError::FrameSize);
        }
        let head = Head::parse(wire);
        if head.kind() != Kind::Data {
            return Ok(None);
        }
        let data = DataHeader::read(head).map_err(|_| DataError::StreamId)?;
        Ok(Some(Self { data, length }))
    }

    /// The decoded stream ID with its reserved bit removed.
    pub fn stream_id(self) -> u32 {
        self.data.stream_id.into()
    }

    /// The declared credit, including the pad-length byte and padding.
    pub fn flow_controlled_len(self) -> usize {
        self.length
    }

    /// Whether the DATA payload starts with its padding length.
    pub fn is_padded(self) -> bool {
        self.data.is_padded()
    }

    /// Whether the peer sets END_STREAM after the complete frame payload.
    pub fn is_end_stream(self) -> bool {
        self.data.is_end_stream()
    }

    /// Lend only the application body from the exact complete caller buffer.
    /// The payload contains no wire-header bytes.
    pub fn borrow(self, payload: &[u8]) -> Result<&[u8], DataError> {
        if payload.len() != self.length {
            return Err(DataError::PayloadLength);
        }
        let range = self.body_range(payload.first().copied())?;
        Ok(&payload[range])
    }

    /// The offsets containing application bytes, excluding padding.
    /// For PADDED, provide the first payload octet after reading it.
    /// Validate and drain the declared length before acting on END_STREAM.
    pub fn body_range(self, first: Option<u8>) -> Result<Range<usize>, DataError> {
        self.data
            .body_range(self.length, first)
            .map_err(|_| DataError::Padding)
    }
}

/// A WINDOW_UPDATE frame could not be decoded.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WindowUpdateError {
    /// The header declared a payload other than four octets.
    FrameSize,
    /// The advertised increment is zero after clearing its reserved bit.
    ZeroIncrement,
}

/// Validated frame metadata for a connection or stream WINDOW_UPDATE.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WindowUpdateHeader(Head);

impl WindowUpdateHeader {
    /// Read the original h2 header. Returns None for another frame type.
    pub fn read(wire: &[u8; FRAME_HEADER_BYTES]) -> Result<Option<Self>, WindowUpdateError> {
        let head = Head::parse(wire);
        if head.kind() != Kind::WindowUpdate {
            return Ok(None);
        }
        if wire[..3] != [0, 0, 4] {
            return Err(WindowUpdateError::FrameSize);
        }
        Ok(Some(Self(head)))
    }

    /// The window to update. None addresses the whole connection.
    pub fn stream_id(self) -> Option<NonZeroU32> {
        NonZeroU32::new(self.0.stream_id().into())
    }

    /// Decode the increment from the complete fixed body using the h2 codec.
    pub fn increment(self, payload: &[u8; 4]) -> Result<NonZeroU32, WindowUpdateError> {
        frame::WindowUpdate::load(self.0, payload)
            .ok()
            .and_then(|update| NonZeroU32::new(update.size_increment()))
            .ok_or(WindowUpdateError::ZeroIncrement)
    }
}

/// A SETTINGS frame body could not be collected.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SettingsBodyError {
    /// An ACK had a payload, or the entry bytes did not match the declared size.
    PayloadLength,
    /// A known setting was outside the original h2 codec's accepted values.
    Value,
}

/// A complete peer SETTINGS frame. Apply its values as one epoch.
#[derive(Debug)]
pub struct PeerSettings(frame::Settings);

impl PeerSettings {
    /// Whether this acknowledges our previous SETTINGS.
    pub fn is_ack(&self) -> bool {
        self.0.is_ack()
    }

    /// The last offered initial stream window, if the frame supplied one.
    pub fn initial_window_size(&self) -> Option<u32> {
        self.0.initial_window_size()
    }

    /// The last offered outgoing frame size, if the frame supplied one.
    pub fn max_frame_size(&self) -> Option<u32> {
        self.0.max_frame_size()
    }
}

/// Collect a SETTINGS body after its frame header has been admitted.
/// Only one partial entry and the final values are retained.
#[derive(Debug)]
pub struct SettingsBody {
    settings: frame::Settings,
    remaining: usize,
    pending: [u8; 6],
    filled: usize,
    failure: Option<SettingsBodyError>,
}

impl SettingsBody {
    /// Start from the declared body length and the header's ACK bit.
    pub fn new(length: usize, is_ack: bool) -> Result<Self, SettingsBodyError> {
        if length % 6 != 0 || (is_ack && length != 0) {
            return Err(SettingsBodyError::PayloadLength);
        }
        Ok(Self {
            settings: if is_ack {
                frame::Settings::ack()
            } else {
                frame::Settings::default()
            },
            remaining: length,
            pending: [0; 6],
            filled: 0,
            failure: None,
        })
    }

    /// Validate every full entry using the same rules as the original codec.
    pub fn feed(&mut self, mut bytes: &[u8]) -> Result<(), SettingsBodyError> {
        if let Some(error) = self.failure {
            return Err(error);
        }
        if bytes.len() > self.remaining {
            self.failure = Some(SettingsBodyError::PayloadLength);
            return Err(SettingsBodyError::PayloadLength);
        }
        self.remaining -= bytes.len();
        while !bytes.is_empty() {
            let take = bytes.len().min(self.pending.len() - self.filled);
            let (entry, rest) = bytes.split_at(take);
            self.pending[self.filled..self.filled + take].copy_from_slice(entry);
            self.filled += take;
            bytes = rest;
            if self.filled == self.pending.len() {
                if self.settings.apply_entry(&self.pending).is_err() {
                    self.failure = Some(SettingsBodyError::Value);
                    return Err(SettingsBodyError::Value);
                }
                self.filled = 0;
            }
        }
        Ok(())
    }

    /// Return settings only after the complete body has been validated.
    pub fn finish(self) -> Result<PeerSettings, SettingsBodyError> {
        if let Some(error) = self.failure {
            return Err(error);
        }
        if self.remaining != 0 {
            return Err(SettingsBodyError::PayloadLength);
        }
        Ok(PeerSettings(self.settings))
    }
}

/// Default send credit for a connection or a stream with no override.
pub const DEFAULT_SEND_WINDOW: u32 = frame::DEFAULT_INITIAL_WINDOW_SIZE;

/// Failure to change the credit of an outbound DATA window.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SendWindowError {
    /// The peer has granted fewer bytes than this DATA payload needs.
    InsufficientCredit,
    /// The operation exceeds the protocol's 31-bit window range.
    FlowControl,
}

/// A peer-granted connection or stream send window using the original h2 ledger.
#[derive(Debug)]
pub struct SendWindow(FlowControl);

impl SendWindow {
    /// Initialize the window from the peer's advertised credit.
    pub fn new(initial: u32) -> Result<Self, SendWindowError> {
        let mut window = Self(FlowControl::new());
        if let Some(initial) = NonZeroU32::new(initial) {
            window.grant(initial)?;
        }
        Ok(window)
    }

    /// The current nonnegative credit available for outbound DATA.
    pub fn available(&self) -> u32 {
        self.0.window_size()
    }

    /// Apply a WINDOW_UPDATE to this window, preserving it on overflow.
    pub fn grant(&mut self, increment: NonZeroU32) -> Result<(), SendWindowError> {
        let increment = increment.get();
        if increment > MAX_WINDOW_SIZE {
            return Err(SendWindowError::FlowControl);
        }
        let mut next = self.0;
        next.inc_window(increment)
            .map_err(|_| SendWindowError::FlowControl)?;
        next.assign_capacity(increment)
            .map_err(|_| SendWindowError::FlowControl)?;
        self.0 = next;
        Ok(())
    }

    /// Apply the peer's changed initial size to an already open stream.
    ///
    /// Apply this only to stream windows. Reductions preserve negative credit,
    /// so later granting bytes does not permit DATA until the debt is paid.
    pub fn adjust_stream_initial(
        &mut self,
        previous: u32,
        initial: u32,
    ) -> Result<(), SendWindowError> {
        if previous > MAX_WINDOW_SIZE || initial > MAX_WINDOW_SIZE {
            return Err(SendWindowError::FlowControl);
        }
        if initial >= previous {
            return NonZeroU32::new(initial - previous)
                .map_or(Ok(()), |increment| self.grant(increment));
        }
        let reduction = previous - initial;
        let mut next = self.0;
        next.dec_send_window(reduction)
            .map_err(|_| SendWindowError::FlowControl)?;
        next.claim_capacity(reduction)
            .map_err(|_| SendWindowError::FlowControl)?;
        self.0 = next;
        Ok(())
    }

    /// Check and stage both windows before the application emits a DATA frame.
    /// The number of octets includes any outbound padding.
    pub fn stage_data<'a>(
        connection: &'a mut Self,
        stream: &'a mut Self,
        octets: usize,
    ) -> Result<SendDebit<'a>, SendWindowError> {
        let octets = u32::try_from(octets).map_err(|_| SendWindowError::InsufficientCredit)?;
        if octets > connection.available().min(stream.available()) {
            return Err(SendWindowError::InsufficientCredit);
        }
        let mut next_connection = connection.0;
        let mut next_stream = stream.0;
        next_connection
            .send_data(octets)
            .map_err(|_| SendWindowError::FlowControl)?;
        next_stream
            .send_data(octets)
            .map_err(|_| SendWindowError::FlowControl)?;
        Ok(SendDebit {
            connection,
            stream,
            next_connection,
            next_stream,
        })
    }
}

/// A pending DATA debit. Dropping it preserves both original windows.
#[derive(Debug)]
pub struct SendDebit<'a> {
    connection: &'a mut SendWindow,
    stream: &'a mut SendWindow,
    next_connection: FlowControl,
    next_stream: FlowControl,
}

impl SendDebit<'_> {
    /// Record the DATA debit after the complete frame was accepted by the writer.
    pub fn commit(self) {
        self.connection.0 = self.next_connection;
        self.stream.0 = self.next_stream;
    }
}

/// An HPACK integer could not be decoded.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HpackIntegerError {
    /// The prefix was outside the accepted range of one to eight bits.
    InvalidPrefix,
    /// The fifth octet indicated another continuation. The decoder is unusable.
    Overflow,
    /// The input ended before the integer completed.
    Incomplete,
}

/// Decode an HPACK integer from borrowed fragments using the original h2 limit.
#[derive(Debug)]
pub struct HpackInteger(IntegerDecoder);

impl HpackInteger {
    /// Start from the number of prefix bits in the next octet.
    pub fn new(prefix_bits: u8) -> Result<Self, HpackIntegerError> {
        IntegerDecoder::new(prefix_bits)
            .map(Self)
            .ok_or(HpackIntegerError::InvalidPrefix)
    }

    /// Return the consumed prefix length and the value, if complete.
    ///
    /// Bytes after the integer remain available to the caller. An overflowing
    /// integer fails even when no further input is provided and cannot resume.
    pub fn feed(&mut self, input: &[u8]) -> Result<(usize, Option<usize>), HpackIntegerError> {
        if let Some(value) = self.0.value().map_err(|_| HpackIntegerError::Overflow)? {
            return Ok((0, Some(value)));
        }
        for (offset, &octet) in input.iter().enumerate() {
            if let Some(value) = self
                .0
                .push(octet)
                .map_err(|_| HpackIntegerError::Overflow)?
            {
                return Ok((offset + 1, Some(value)));
            }
        }
        Ok((input.len(), None))
    }

    /// Return the completed value or reject truncated or overflowing input.
    pub fn finish(self) -> Result<usize, HpackIntegerError> {
        self.0
            .value()
            .map_err(|_| HpackIntegerError::Overflow)?
            .ok_or(HpackIntegerError::Incomplete)
    }
}

/// Invalid or incomplete HPACK representation head.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HpackHeadError {
    /// The first octet did not name a representation.
    InvalidRepresentation,
    /// An indexed field used the forbidden index zero.
    InvalidIndex,
    /// The representation's integer could not be read.
    Integer(HpackIntegerError),
}

/// One decoded representation head before header strings and table policy.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HpackHead {
    representation: HpackRepresentation,
    argument: usize,
}

impl HpackHead {
    fn checked(
        representation: HpackRepresentation,
        argument: usize,
    ) -> Result<Self, HpackHeadError> {
        if representation == HpackRepresentation::Indexed {
            require_table_index(argument).map_err(|_| HpackHeadError::InvalidIndex)?;
        }
        Ok(Self {
            representation,
            argument,
        })
    }

    /// The representation selected by the first octet.
    pub fn representation(self) -> HpackRepresentation {
        self.representation
    }

    /// The field index, literal name index, or proposed table size.
    /// A literal name index of zero indicates an inline name.
    pub fn argument(self) -> usize {
        self.argument
    }
}

/// Read one HPACK representation head without retaining its input.
#[derive(Debug)]
pub struct HpackHeadDecoder {
    representation: HpackRepresentation,
    integer: HpackInteger,
}

impl HpackHeadDecoder {
    /// Read the first octet. Validate the numeric head with feed or finish.
    pub fn new(first: u8) -> Result<Self, HpackHeadError> {
        let representation =
            HpackRepresentation::load(first).map_err(|_| HpackHeadError::InvalidRepresentation)?;
        let mut integer =
            HpackInteger::new(representation.prefix_bits()).map_err(HpackHeadError::Integer)?;
        integer.feed(&[first]).map_err(HpackHeadError::Integer)?;
        Ok(Self {
            representation,
            integer,
        })
    }

    /// Inspect the kind before reading any continuation. Apply the header
    /// block's size-update placement rule here, before later integer errors.
    pub fn representation(&self) -> HpackRepresentation {
        self.representation
    }

    /// Return the consumed continuation length and head, if complete.
    /// Following string or representation bytes remain unconsumed.
    /// An invalid index or overflowing integer leaves this head unusable.
    pub fn feed(&mut self, input: &[u8]) -> Result<(usize, Option<HpackHead>), HpackHeadError> {
        let (consumed, argument) = self.integer.feed(input).map_err(HpackHeadError::Integer)?;
        let head = argument
            .map(|argument| HpackHead::checked(self.representation, argument))
            .transpose()?;
        Ok((consumed, head))
    }

    /// Verify that the representation head completed at the block boundary.
    pub fn finish(self) -> Result<HpackHead, HpackHeadError> {
        let argument = self.integer.finish().map_err(HpackHeadError::Integer)?;
        HpackHead::checked(self.representation, argument)
    }
}

/// Lend the original static-table name and value without allocating a field.
/// Returns None for index zero and for indices in the dynamic table.
pub fn with_hpack_static_field<T>(
    index: usize,
    visit: impl FnOnce(&[u8], &[u8]) -> T,
) -> Option<T> {
    let field = static_header(index)?;
    Some(visit(field.name().as_slice(), field.value_slice()))
}

/// An HPACK Huffman string could not be decoded.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HpackHuffmanError {
    /// The encoded bytes contained an invalid Huffman code or final padding.
    InvalidCode,
    /// The input ended before the declared encoded length.
    Incomplete,
    /// The decoder is unusable after a previous callback or decoding failure.
    Failed,
}

/// Failure while feeding an HPACK Huffman string to a caller-owned sink.
#[derive(Debug, Eq, PartialEq)]
pub enum HpackHuffmanFeedError<E> {
    /// The string is invalid or the decoder has already failed.
    Decode(HpackHuffmanError),
    /// The sink failed with this error. No further output was attempted.
    Output(E),
}

/// Decode one HPACK Huffman string without retaining its input or allocating output.
///
/// The caller supplies the encoded string length from its HPACK prefix. Collect
/// the decoded bytes provisionally until [`Self::finish`] verifies the padding.
/// Discard provisional output if decoding or the sink fails.
#[derive(Debug)]
pub struct HpackHuffmanString {
    decoder: Option<huffman::Decoder>,
    remaining: usize,
}

impl HpackHuffmanString {
    /// Start a string with this declared encoded length, excluding its prefix.
    pub fn new(encoded_len: usize) -> Self {
        Self {
            decoder: Some(huffman::Decoder::new()),
            remaining: encoded_len,
        }
    }

    /// Inspect a borrowed prefix and return its consumed encoded length on success.
    ///
    /// Excess input remains available for the next string or representation. A
    /// callback or decoding failure makes the string unusable and stops output
    /// immediately, including any further output from the current encoded byte.
    pub fn feed<E>(
        &mut self,
        input: &[u8],
        mut emit: impl FnMut(u8) -> Result<(), E>,
    ) -> Result<usize, HpackHuffmanFeedError<E>> {
        let mut decoder = self
            .decoder
            .take()
            .ok_or(HpackHuffmanFeedError::Decode(HpackHuffmanError::Failed))?;
        let consumed = input.len().min(self.remaining);
        for &byte in &input[..consumed] {
            decoder.decode_byte(
                byte,
                |octet| emit(octet).map_err(HpackHuffmanFeedError::Output),
                |_| HpackHuffmanFeedError::Decode(HpackHuffmanError::InvalidCode),
            )?;
        }
        self.decoder = Some(decoder);
        self.remaining -= consumed;
        Ok(consumed)
    }

    /// Verify that the complete input ended with valid Huffman padding.
    pub fn finish(self) -> Result<(), HpackHuffmanError> {
        let decoder = self.decoder.ok_or(HpackHuffmanError::Failed)?;
        if self.remaining != 0 {
            return Err(HpackHuffmanError::Incomplete);
        }
        if !decoder.is_final() {
            return Err(HpackHuffmanError::InvalidCode);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::Data;
    use crate::hpack::DecoderError;
    use bytes::{Bytes, BytesMut};

    #[test]
    fn borrowed_huffman_preserves_the_original_output_and_input_suffix() {
        let decoded: Vec<u8> = (0..=u8::MAX).collect();
        let mut wire = BytesMut::new();
        huffman::encode(&decoded, &mut wire);
        let encoded_len = wire.len();
        let native = huffman::decode(&wire, &mut BytesMut::new()).unwrap();
        ::core::assert_eq!(&native[..], &decoded[..]);
        wire.extend_from_slice(b"tail");

        for split in 0..=encoded_len {
            let mut streamed = HpackHuffmanString::new(encoded_len);
            let mut output = Vec::new();
            let mut emit = |byte| {
                output.push(byte);
                Ok::<_, ()>(())
            };
            ::core::assert_eq!(streamed.feed(&wire[..split], &mut emit), Ok(split));
            let used = streamed.feed(&wire[split..], emit).unwrap();
            ::core::assert_eq!(&wire[split + used..], b"tail");
            ::core::assert_eq!(streamed.finish(), Ok(()));
            ::core::assert_eq!(&output[..], &native[..]);
        }

        let mut empty = HpackHuffmanString::new(0);
        ::core::assert_eq!(empty.feed(b"tail", |_| Err(())), Ok(0));
        ::core::assert_eq!(empty.finish(), Ok(()));
    }

    #[test]
    fn borrowed_huffman_cancellation_stops_before_second_output_of_a_byte() {
        let wire = [0x18, 0xc7];
        let native = huffman::decode(&wire, &mut BytesMut::new()).unwrap();
        ::core::assert_eq!(&native[..], b"aaa");

        let mut streamed = HpackHuffmanString::new(wire.len());
        let mut output = Vec::new();
        ::core::assert_eq!(
            streamed.feed(&wire[..1], |byte| {
                output.push(byte);
                Ok::<_, ()>(())
            }),
            Ok(1)
        );
        ::core::assert_eq!(&output[..], b"a");

        ::core::assert_eq!(
            streamed.feed(&wire[1..], |byte| {
                output.push(byte);
                Err("cancelled sink")
            }),
            Err(HpackHuffmanFeedError::Output("cancelled sink"))
        );
        ::core::assert_eq!(&output[..], b"aa");
        ::core::assert_eq!(
            streamed.feed(&wire[1..], |_| Err("called after cancellation")),
            Err(HpackHuffmanFeedError::Decode(HpackHuffmanError::Failed))
        );
        ::core::assert_eq!(streamed.finish(), Err(HpackHuffmanError::Failed));
    }

    #[test]
    fn borrowed_huffman_rejects_eos_bad_padding_and_truncation() {
        let mut truncated = HpackHuffmanString::new(2);
        ::core::assert_eq!(truncated.feed(&[0x1f], |_| Ok::<_, ()>(())), Ok(1));
        ::core::assert_eq!(truncated.finish(), Err(HpackHuffmanError::Incomplete));

        let invalid_padding = [0];
        ::core::assert_eq!(
            huffman::decode(&invalid_padding, &mut BytesMut::new()),
            Err(DecoderError::InvalidHuffmanCode)
        );
        let mut padding = HpackHuffmanString::new(invalid_padding.len());
        ::core::assert_eq!(padding.feed(&invalid_padding, |_| Ok::<_, ()>(())), Ok(1));
        ::core::assert_eq!(padding.finish(), Err(HpackHuffmanError::InvalidCode));

        let invalid_eos = [0xff; 4];
        ::core::assert_eq!(
            huffman::decode(&invalid_eos, &mut BytesMut::new()),
            Err(DecoderError::InvalidHuffmanCode)
        );
        let mut eos = HpackHuffmanString::new(invalid_eos.len());
        ::core::assert_eq!(
            eos.feed(&invalid_eos[..3], |_| Err("partial EOS produced output")),
            Ok(3)
        );
        ::core::assert_eq!(
            eos.feed(&invalid_eos[3..], |_| Err("invalid EOS produced output")),
            Err(HpackHuffmanFeedError::Decode(
                HpackHuffmanError::InvalidCode
            ))
        );
        ::core::assert_eq!(
            eos.feed(&[], |_| Err("called after invalid EOS")),
            Err(HpackHuffmanFeedError::Decode(HpackHuffmanError::Failed))
        );
        ::core::assert_eq!(eos.finish(), Err(HpackHuffmanError::Failed));
    }

    fn header(length: usize, kind: u8, flags: u8, stream: u32) -> [u8; FRAME_HEADER_BYTES] {
        let length = (length as u32).to_be_bytes();
        let stream = stream.to_be_bytes();
        [
            length[1], length[2], length[3], kind, flags, stream[0], stream[1], stream[2],
            stream[3],
        ]
    }

    #[test]
    fn unpadded_data_output_is_the_native_fixed_header() {
        for length in [0, 1, 16_384, 0x00ff_ffff] {
            for stream_id in [1, u32::from(frame::StreamId::MAX)] {
                for end_stream in [false, true] {
                    let id = NonZeroU32::new(stream_id).unwrap();
                    let wire = DataFrameHeader::encode_unpadded(id, length, end_stream).unwrap();
                    ::core::assert_eq!(wire, header(length, 0, u8::from(end_stream), stream_id));
                    let decoded = DataFrameHeader::read(&wire, length).unwrap().unwrap();
                    ::core::assert_eq!(decoded.stream_id(), stream_id);
                    ::core::assert_eq!(decoded.flow_controlled_len(), length);
                    ::core::assert_eq!(decoded.is_end_stream(), end_stream);
                    ::core::assert!(!decoded.is_padded());
                }
            }
        }
        ::core::assert_eq!(
            DataFrameHeader::encode_unpadded(NonZeroU32::new(1).unwrap(), 1 << 24, false),
            Err(DataError::FrameSize),
        );
        ::core::assert_eq!(
            DataFrameHeader::encode_unpadded(NonZeroU32::new(1 << 31).unwrap(), 0, false),
            Err(DataError::StreamId),
        );
    }

    #[test]
    fn window_increment_matches_the_original_decoder_for_reserved_bits_and_limits() {
        for length in [0, 3, 4, 5] {
            for stream in [0, 1, 0x8000_0000, 0x8000_0001, u32::MAX] {
                let wire = header(length, 8, 0xff, stream);
                let result = WindowUpdateHeader::read(&wire);
                if length != 4 {
                    ::core::assert_eq!(result, Err(WindowUpdateError::FrameSize));
                    continue;
                }
                let typed = result.unwrap().unwrap();
                ::core::assert_eq!(typed.stream_id(), NonZeroU32::new(stream & 0x7fff_ffff));
                for increment in [0, 1, 0x7fff_ffff, 0x8000_0000, 0x8000_0001, u32::MAX] {
                    let bytes = increment.to_be_bytes();
                    let native = frame::WindowUpdate::load(Head::parse(&wire), &bytes)
                        .map(|update| update.size_increment());
                    ::core::assert_eq!(
                        typed.increment(&bytes).map(NonZeroU32::get).ok(),
                        native.ok()
                    );
                }
                ::core::assert_eq!(
                    typed.increment(&[128, 0, 0, 0]),
                    Err(WindowUpdateError::ZeroIncrement)
                );
            }
        }
        ::core::assert_eq!(WindowUpdateHeader::read(&header(8, 6, 0, 0)), Ok(None));
    }

    #[test]
    fn settings_fragments_match_the_original_codec_and_only_publish_complete_values() {
        let payload = [
            0, 4, 0, 0, 0, 1, 0xff, 0xff, 8, 9, 2, 3, 0, 4, 0, 0, 0, 99, 0, 5, 0, 0, 64, 0,
        ];
        let head = Head::parse(&header(payload.len(), 4, 0, 0));
        let original = frame::Settings::load(head, &payload).unwrap();
        for split in 0..=payload.len() {
            let mut settings = SettingsBody::new(payload.len(), false).unwrap();
            settings.feed(&payload[..split]).unwrap();
            settings.feed(&payload[split..]).unwrap();
            let peer = settings.finish().unwrap();
            ::core::assert!(peer.0 == original);
            ::core::assert_eq!(peer.initial_window_size(), Some(99));
        }

        for invalid in [
            [0, 2, 0, 0, 0, 2],
            [0, 4, 128, 0, 0, 0],
            [0, 5, 0, 0, 63, 255],
            [0, 8, 0, 0, 0, 2],
        ] {
            let mut settings = SettingsBody::new(6, false).unwrap();
            settings.feed(&invalid[..3]).unwrap();
            ::core::assert_eq!(settings.feed(&invalid[3..]), Err(SettingsBodyError::Value));
            ::core::assert_eq!(settings.finish().err(), Some(SettingsBodyError::Value));
        }
        let mut truncated = SettingsBody::new(6, false).unwrap();
        truncated.feed(&payload[..5]).unwrap();
        ::core::assert_eq!(
            truncated.finish().err(),
            Some(SettingsBodyError::PayloadLength)
        );
        ::core::assert_eq!(
            SettingsBody::new(6, true).err(),
            Some(SettingsBodyError::PayloadLength)
        );
        ::core::assert!(SettingsBody::new(0, true)
            .unwrap()
            .finish()
            .unwrap()
            .is_ack());
    }

    #[test]
    fn outbound_data_changes_both_windows_after_commit_and_preserves_failed_grants() {
        let mut connection = SendWindow::new(8).unwrap();
        let mut stream = SendWindow::new(4).unwrap();
        ::core::assert_eq!(
            SendWindow::stage_data(&mut connection, &mut stream, 5).err(),
            Some(SendWindowError::InsufficientCredit),
        );
        {
            let _pending = SendWindow::stage_data(&mut connection, &mut stream, 3).unwrap();
        }
        ::core::assert_eq!((connection.available(), stream.available()), (8, 4));
        SendWindow::stage_data(&mut connection, &mut stream, 4)
            .unwrap()
            .commit();
        ::core::assert_eq!((connection.available(), stream.available()), (4, 0));
        SendWindow::stage_data(&mut connection, &mut stream, 0)
            .unwrap()
            .commit();
        stream.grant(NonZeroU32::new(3).unwrap()).unwrap();
        SendWindow::stage_data(&mut connection, &mut stream, 3)
            .unwrap()
            .commit();
        ::core::assert_eq!((connection.available(), stream.available()), (1, 0));

        let mut full = SendWindow::new(MAX_WINDOW_SIZE).unwrap();
        ::core::assert_eq!(
            full.grant(NonZeroU32::new(1).unwrap()),
            Err(SendWindowError::FlowControl),
        );
        ::core::assert_eq!(full.available(), MAX_WINDOW_SIZE);
    }

    #[test]
    fn reduced_initial_stream_window_preserves_negative_credit() {
        let mut connection = SendWindow::new(8).unwrap();
        let mut stream = SendWindow::new(4).unwrap();
        SendWindow::stage_data(&mut connection, &mut stream, 4)
            .unwrap()
            .commit();
        stream.adjust_stream_initial(4, 1).unwrap();
        stream.grant(NonZeroU32::new(2).unwrap()).unwrap();
        ::core::assert_eq!(stream.available(), 0);
        ::core::assert_eq!(
            SendWindow::stage_data(&mut connection, &mut stream, 1).err(),
            Some(SendWindowError::InsufficientCredit),
        );
        stream.grant(NonZeroU32::new(2).unwrap()).unwrap();
        ::core::assert_eq!(stream.available(), 1);
        stream.adjust_stream_initial(1, 3).unwrap();
        ::core::assert_eq!((connection.available(), stream.available()), (4, 3));
        SendWindow::stage_data(&mut connection, &mut stream, 3)
            .unwrap()
            .commit();
        ::core::assert_eq!((connection.available(), stream.available()), (1, 0));

        let mut full = SendWindow::new(MAX_WINDOW_SIZE).unwrap();
        ::core::assert_eq!(
            full.adjust_stream_initial(0, 1),
            Err(SendWindowError::FlowControl),
        );
        ::core::assert_eq!(full.available(), MAX_WINDOW_SIZE);
    }

    #[test]
    fn ranges_match_the_owned_decoder_for_every_pad_octet() {
        for length in [0, 1, 16, 255, 256, 16_384] {
            for flag in [0x0, 0x1, 0x8, 0x9, 0xff] {
                for octet in 0..=255_u8 {
                    let wire = header(length, 0, flag, 0x8000_0001);
                    let mut payload = Vec::new();
                    payload.resize(length, 4);
                    if let Some(first) = payload.first_mut() {
                        *first = octet;
                    }
                    let metadata = DataFrameHeader::read(&wire, 16_384).unwrap().unwrap();
                    let borrowed = metadata.body_range(payload.first().copied());
                    let owned = Data::load(Head::parse(&wire), Bytes::copy_from_slice(&payload));
                    let expected = if flag & 8 == 0 {
                        Ok(0..length)
                    } else if usize::from(octet) >= length {
                        Err(DataError::Padding)
                    } else {
                        Ok(1..length - usize::from(octet))
                    };
                    ::core::assert_eq!(borrowed, expected);
                    match borrowed {
                        Ok(range) => {
                            let owned = owned.unwrap();
                            let bytes = metadata.borrow(&payload).unwrap();
                            ::core::assert_eq!(
                                bytes.as_ptr(),
                                payload.as_ptr().wrapping_add(range.start)
                            );
                            ::core::assert_eq!(bytes, owned.payload().as_ref());
                            ::core::assert_eq!(
                                metadata.flow_controlled_len(),
                                owned.flow_controlled_len()
                            );
                            ::core::assert_eq!(metadata.is_end_stream(), owned.is_end_stream());
                            ::core::assert_eq!(metadata.stream_id(), u32::from(owned.stream_id()));
                        }
                        Err(error) => {
                            ::core::assert_eq!(error, DataError::Padding);
                            ::core::assert_eq!(owned.unwrap_err(), frame::Error::TooMuchPadding);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn invalid_lengths_and_streams_are_rejected_before_body_processing() {
        ::core::assert!(::core::matches!(
            DataFrameHeader::read(&header(16_385, 0, 0, 1), 16_384),
            Err(DataError::FrameSize),
        ));
        ::core::assert!(::core::matches!(
            DataFrameHeader::read(&header(0, 0, 0, 0x8000_0000), 16_384),
            Err(DataError::StreamId),
        ));
        ::core::assert!(DataFrameHeader::read(&header(16_384, 1, 0, 1), 16_384)
            .unwrap()
            .is_none());
        let padded = DataFrameHeader::read(&header(1, 0, 0x9, 1), 16_384)
            .unwrap()
            .unwrap();
        ::core::assert!(padded.is_padded());
        ::core::assert_eq!(padded.body_range(None), Err(DataError::Padding));
        ::core::assert_eq!(padded.body_range(Some(0)), Ok(1..1));
        ::core::assert_eq!(padded.borrow(&[]), Err(DataError::PayloadLength));
        ::core::assert_eq!(padded.borrow(&[0, 1]), Err(DataError::PayloadLength));
    }
}
