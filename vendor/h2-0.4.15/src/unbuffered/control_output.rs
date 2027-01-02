use super::FRAME_HEADER_BYTES;
use crate::frame::{GoAway, Head, Kind, Ping, Reason, Reset, Settings, StreamId, WindowUpdate};
use std::num::NonZeroU32;

/// Failure to encode an outbound connection or stream control frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ControlEncodeError {
    /// The destination cannot fit the complete frame.
    ShortOutput,
    /// A stream ID sets its reserved bit, or an RST_STREAM uses stream zero.
    StreamId,
    /// A WINDOW_UPDATE increment is zero or exceeds the 31-bit wire domain.
    WindowIncrement,
    /// The header block exceeds the 24-bit wire frame length.
    FrameSize,
}

/// Encode the wire header for a complete, unpadded HPACK response block.
pub fn encode_response_head(
    stream: NonZeroU32,
    length: usize,
    end_stream: bool,
) -> Result<[u8; FRAME_HEADER_BYTES], ControlEncodeError> {
    if stream.get() > u32::from(StreamId::MAX) {
        return Err(ControlEncodeError::StreamId);
    }
    if length > 0x00ff_ffff {
        return Err(ControlEncodeError::FrameSize);
    }
    let mut wire = [0; FRAME_HEADER_BYTES];
    Head::new(
        Kind::Headers,
        0x4 | u8::from(end_stream),
        stream.get().into(),
    )
    .encode(length, &mut &mut wire[..]);
    Ok(wire)
}

/// A fixed-length HTTP/2 control frame for caller-owned output.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ControlFrame {
    /// Initial server SETTINGS advertising a single concurrent peer stream.
    SingleStreamSettings,
    /// Acknowledge precisely the eight octets of a peer PING.
    PingAck([u8; 8]),
    /// Reset an already selected stream.
    Reset {
        /// The nonzero stream ID to reset.
        stream_id: u32,
        /// The HTTP/2 stream error code.
        reason: Reason,
    },
    /// Send a connection GOAWAY without additional debug data.
    GoAway {
        /// The last processed peer stream, or zero if none was processed.
        last_stream_id: u32,
        /// The HTTP/2 connection error code, including NO_ERROR.
        reason: Reason,
    },
    /// Return flow credit after consuming input.
    WindowUpdate {
        /// The stream ID, or zero for the connection window.
        stream_id: u32,
        /// The positive 31-bit credit increment.
        increment: u32,
    },
}

impl ControlFrame {
    /// Return the complete frame size, including its nine-byte header.
    pub fn encoded_len(self) -> usize {
        FRAME_HEADER_BYTES
            + match self {
                Self::SingleStreamSettings => 6,
                Self::Reset { .. } | Self::WindowUpdate { .. } => 4,
                Self::GoAway { .. } | Self::PingAck(_) => 8,
            }
    }

    /// Encode with the original h2 frame codecs. A short destination or
    /// invalid field leaves the destination unchanged.
    pub fn encode(self, output: &mut [u8]) -> Result<usize, ControlEncodeError> {
        let max = u32::from(StreamId::MAX);
        match self {
            Self::Reset { stream_id, .. } if stream_id == 0 || stream_id > max => {
                return Err(ControlEncodeError::StreamId);
            }
            Self::GoAway { last_stream_id, .. } if last_stream_id > max => {
                return Err(ControlEncodeError::StreamId);
            }
            Self::WindowUpdate { stream_id, .. } if stream_id > max => {
                return Err(ControlEncodeError::StreamId);
            }
            Self::WindowUpdate { increment, .. } if increment == 0 || increment > max => {
                return Err(ControlEncodeError::WindowIncrement);
            }
            _ => {}
        }

        let length = self.encoded_len();
        let mut dst = output
            .get_mut(..length)
            .ok_or(ControlEncodeError::ShortOutput)?;
        match self {
            Self::SingleStreamSettings => {
                let mut settings = Settings::default();
                settings.set_max_concurrent_streams(Some(1));
                settings.encode(&mut dst);
            }
            Self::PingAck(payload) => Ping::pong(payload).encode(&mut dst),
            Self::Reset { stream_id, reason } => {
                Reset::new(stream_id.into(), reason).encode(&mut dst)
            }
            Self::GoAway {
                last_stream_id,
                reason,
            } => {
                GoAway::new(last_stream_id.into(), reason).encode(&mut dst);
            }
            Self::WindowUpdate {
                stream_id,
                increment,
            } => {
                WindowUpdate::new(stream_id.into(), increment).encode(&mut dst);
            }
        }
        Ok(length)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytes::BytesMut;

    fn assert_wire(frame: ControlFrame, native: &[u8]) {
        let mut output = [0xa5; 32];
        let untouched = output;
        ::core::assert_eq!(frame.encoded_len(), native.len());
        ::core::assert_eq!(
            frame.encode(&mut output[..native.len() - 1]),
            Err(ControlEncodeError::ShortOutput)
        );
        ::core::assert_eq!(output, untouched);
        let written = frame.encode(&mut output).unwrap();
        ::core::assert_eq!(written, native.len());
        ::core::assert_eq!(&output[..written], native);
        ::core::assert_eq!(&output[written..], &untouched[written..]);
    }

    #[test]
    fn fixed_controls_are_exact_stock_wire_images() {
        let mut settings = Settings::default();
        settings.set_max_concurrent_streams(Some(1));
        let mut stock = BytesMut::new();
        settings.encode(&mut stock);
        ::core::assert_eq!(&stock[..], &[0, 0, 6, 4, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0, 1]);
        assert_wire(ControlFrame::SingleStreamSettings, &stock);
        stock.clear();
        let payload = *b"wireping";
        Ping::pong(payload).encode(&mut stock);
        assert_wire(ControlFrame::PingAck(payload), &stock);

        let max = u32::from(StreamId::MAX);
        for (stream_id, reason) in [
            (1, Reason::REFUSED_STREAM),
            (max, Reason::from(0xf102_0304_u32)),
        ] {
            stock.clear();
            Reset::new(stream_id.into(), reason).encode(&mut stock);
            assert_wire(ControlFrame::Reset { stream_id, reason }, &stock);
        }
        for (last_stream_id, reason) in [(0, Reason::NO_ERROR), (max, Reason::PROTOCOL_ERROR)] {
            stock.clear();
            GoAway::new(last_stream_id.into(), reason).encode(&mut stock);
            assert_wire(
                ControlFrame::GoAway {
                    last_stream_id,
                    reason,
                },
                &stock,
            );
        }
        for (stream_id, increment) in [(0, 1), (max, max)] {
            stock.clear();
            WindowUpdate::new(stream_id.into(), increment).encode(&mut stock);
            assert_wire(
                ControlFrame::WindowUpdate {
                    stream_id,
                    increment,
                },
                &stock,
            );
        }
    }

    #[test]
    fn invalid_control_fields_leave_the_destination_untouched() {
        let outside = u32::from(StreamId::MAX) + 1;
        for (frame, expected) in [
            (
                ControlFrame::Reset {
                    stream_id: 0,
                    reason: Reason::REFUSED_STREAM,
                },
                ControlEncodeError::StreamId,
            ),
            (
                ControlFrame::Reset {
                    stream_id: outside,
                    reason: Reason::REFUSED_STREAM,
                },
                ControlEncodeError::StreamId,
            ),
            (
                ControlFrame::GoAway {
                    last_stream_id: outside,
                    reason: Reason::NO_ERROR,
                },
                ControlEncodeError::StreamId,
            ),
            (
                ControlFrame::WindowUpdate {
                    stream_id: outside,
                    increment: 1,
                },
                ControlEncodeError::StreamId,
            ),
            (
                ControlFrame::WindowUpdate {
                    stream_id: 0,
                    increment: 0,
                },
                ControlEncodeError::WindowIncrement,
            ),
            (
                ControlFrame::WindowUpdate {
                    stream_id: 1,
                    increment: outside,
                },
                ControlEncodeError::WindowIncrement,
            ),
        ] {
            let mut output = [0x81; 32];
            ::core::assert_eq!(frame.encode(&mut output), Err(expected));
            ::core::assert_eq!(output, [0x81; 32]);
        }
    }

    #[test]
    fn response_header_marks_the_complete_hpack_block() {
        let id = NonZeroU32::new(7).unwrap();
        ::core::assert_eq!(
            encode_response_head(id, 16_384, false).unwrap(),
            [0, 0x40, 0, 1, 4, 0, 0, 0, 7],
        );
        ::core::assert_eq!(
            encode_response_head(id, 1, true).unwrap(),
            [0, 0, 1, 1, 5, 0, 0, 0, 7],
        );
        ::core::assert_eq!(
            encode_response_head(id, 1 << 24, true),
            Err(ControlEncodeError::FrameSize),
        );
        ::core::assert_eq!(
            encode_response_head(NonZeroU32::new(1 << 31).unwrap(), 0, false),
            Err(ControlEncodeError::StreamId),
        );
    }
}
