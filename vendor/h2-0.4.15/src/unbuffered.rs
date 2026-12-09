//! Inspect HTTP/2 DATA backed by an already admitted caller-owned transport.

use crate::frame::{self, DataHeader, Head, Kind};
use std::ops::Range;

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::Data;
    use bytes::Bytes;

    fn header(length: usize, kind: u8, flags: u8, stream: u32) -> [u8; FRAME_HEADER_BYTES] {
        let length = (length as u32).to_be_bytes();
        let stream = stream.to_be_bytes();
        [
            length[1], length[2], length[3], kind, flags, stream[0], stream[1], stream[2],
            stream[3],
        ]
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
