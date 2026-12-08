use core::mem;
use core::ops::Range;

use super::buffers::BufferProgress;
use crate::error::InvalidMessage;
use crate::msgs::codec::{Codec, u24};
use crate::msgs::message::InboundPlainMessage;
use crate::{ContentType, ProtocolVersion};

#[derive(Debug)]
pub(crate) struct HandshakeDeframer {
    /// Contiguous handshake bytes in the caller's wire buffer. Compaction moves
    /// only the newly decrypted payload and leaves unprocessed records in place.
    pending: Range<usize>,
    version: ProtocolVersion,
    next_size: Option<usize>,
    /// The original wire extent is retained until every handshake byte is used.
    outer_discard: usize,
}

impl HandshakeDeframer {
    pub(crate) fn input_message(
        &mut self,
        version: ProtocolVersion,
        payload: Range<usize>,
        buffer: &mut [u8],
        outer_discard: usize,
    ) -> Result<(), InvalidMessage> {
        debug_assert!(self.outer_discard <= outer_discard);
        if self.pending.is_empty() {
            self.pending = payload;
            self.version = version;
        } else {
            let length = payload.len();
            buffer.copy_within(payload, self.pending.end);
            self.pending.end += length;
        }
        self.outer_discard = outer_discard;
        self.next_size = None;

        let pending = &buffer[self.pending.clone()];
        let mut remaining = pending;
        // Check the complete flight before yielding its first message, including
        // a declared size whose payload has yet to arrive.
        while let Some(length) = handshake_length(remaining) {
            if length > MAX_HANDSHAKE_SIZE + HANDSHAKE_HEADER_LEN {
                return Err(InvalidMessage::HandshakePayloadTooLarge);
            }
            let Some(rest) = remaining.get(length..) else {
                break;
            };
            remaining = rest;
        }
        self.next_size = complete_size(pending);
        Ok(())
    }

    pub(crate) fn progress(&self) -> BufferProgress {
        BufferProgress::new(self.outer_discard)
    }

    pub(crate) fn has_message_ready(&self) -> bool {
        self.next_size.is_some()
    }

    pub(crate) fn is_active(&self) -> bool {
        !self.pending.is_empty()
    }

    pub(crate) fn is_aligned(&self) -> bool {
        !self.is_active()
    }

    pub(crate) fn iter<'a, 'b>(&'a mut self, buffer: &'b [u8]) -> HandshakeIter<'a, 'b> {
        HandshakeIter {
            deframer: self,
            buffer,
        }
    }
}

impl Default for HandshakeDeframer {
    fn default() -> Self {
        Self {
            pending: 0..0,
            version: ProtocolVersion::TLSv1_3,
            next_size: None,
            outer_discard: 0,
        }
    }
}

pub(crate) struct HandshakeIter<'a, 'b> {
    deframer: &'a mut HandshakeDeframer,
    buffer: &'b [u8],
}

impl<'b> Iterator for HandshakeIter<'_, 'b> {
    type Item = (InboundPlainMessage<'b>, usize);

    fn next(&mut self) -> Option<Self::Item> {
        let length = self.deframer.next_size?;
        let start = self.deframer.pending.start;
        let end = start + length;
        self.deframer.pending.start = end;
        self.deframer.next_size = complete_size(&self.buffer[self.deframer.pending.clone()]);
        let discard = if self.deframer.pending.is_empty() {
            mem::take(&mut self.deframer.outer_discard)
        } else {
            0
        };

        Some((
            InboundPlainMessage {
                typ: ContentType::Handshake,
                version: self.deframer.version,
                payload: &self.buffer[start..end],
            },
            discard,
        ))
    }
}

fn handshake_length(bytes: &[u8]) -> Option<usize> {
    let header = bytes.get(..HANDSHAKE_HEADER_LEN)?;
    // The remaining three handshake header bytes carry the body length.
    let body: usize = u24::read_bytes(&header[1..]).unwrap().into();
    Some(HANDSHAKE_HEADER_LEN + body)
}

fn complete_size(bytes: &[u8]) -> Option<usize> {
    handshake_length(bytes).filter(|&length| length <= bytes.len())
}

const HANDSHAKE_HEADER_LEN: usize = 1 + 3;

/// TLS allows for handshake messages of up to 16MB. We restrict that to 64KB.
const MAX_HANDSHAKE_SIZE: usize = 0xffff;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::msgs::deframer::DeframerIter;
    use crate::msgs::deframer::buffers::Locator;

    fn add_bytes(
        hs: &mut HandshakeDeframer,
        input: &mut [u8],
        payload: Range<usize>,
    ) -> Result<(), InvalidMessage> {
        let end = payload.end;
        hs.input_message(ProtocolVersion::TLSv1_3, payload, input, end)
    }

    #[test]
    fn coalesces_a_split_header_and_preserves_the_following_wire() {
        let mut input = [0, 0, 0, 0x21, 0, 0, 0, 0, 0x01, 0xff, 0x00, 0x01];
        let mut hs = HandshakeDeframer::default();
        add_bytes(&mut hs, &mut input, 3..4).unwrap();
        assert!(!hs.has_message_ready());
        add_bytes(&mut hs, &mut input, 4..6).unwrap();
        assert!(!hs.has_message_ready());
        add_bytes(&mut hs, &mut input, 8..10).unwrap();

        let (msg, discard) = hs.iter(&input).next().unwrap();
        assert_eq!(msg.typ, ContentType::Handshake);
        assert_eq!(msg.version, ProtocolVersion::TLSv1_3);
        assert_eq!(msg.payload, &[0x21, 0, 0, 0x01, 0xff]);
        assert_eq!(&input[discard..], &[0, 1]);
    }

    #[test]
    fn appends_the_payload_of_an_incomplete_message() {
        let mut input = [0, 0, 0, 0x21, 0, 0, 5, 0, 0, 1, 2, 3, 4, 5, 0];
        let mut hs = HandshakeDeframer::default();

        add_bytes(&mut hs, &mut input, 3..7).unwrap();
        assert!(!hs.has_message_ready());
        add_bytes(&mut hs, &mut input, 9..14).unwrap();

        let (msg, discard) = hs.iter(&input).next().unwrap();
        assert_eq!(msg.payload, &[0x21, 0, 0, 5, 1, 2, 3, 4, 5]);
        assert_eq!(&input[discard..], &[0]);
    }

    #[test]
    fn rejects_an_oversized_length_even_when_its_header_is_split() {
        let mut input = [0x21, 0x01, 0, 0xff, 0, 0xab, 0xff];
        let mut hs = HandshakeDeframer::default();

        add_bytes(&mut hs, &mut input, 0..3).unwrap();
        assert_eq!(
            add_bytes(&mut hs, &mut input, 4..6),
            Err(InvalidMessage::HandshakePayloadTooLarge),
        );
    }

    #[test]
    fn iter_only_returns_complete_messages() {
        let mut input = [0, 0, 0, 0x21, 0, 0, 1, 0xab, 0x21, 0, 0, 1];
        let mut hs = HandshakeDeframer::default();
        add_bytes(&mut hs, &mut input, 3..8).unwrap();
        add_bytes(&mut hs, &mut input, 8..12).unwrap();

        let mut iter = hs.iter(&input);
        let (msg, discard) = iter.next().unwrap();
        assert!(iter.next().is_none());
        assert_eq!(msg.payload, &[0x21, 0, 0, 1, 0xab]);
        assert_eq!(discard, 0);
        assert!(hs.is_active());
    }

    #[test]
    fn handshake_flight() {
        let mut input = include_bytes!("../../testdata/handshake-test.1.bin").to_vec();
        let locator = Locator::new(&input);
        let mut hs = HandshakeDeframer::default();
        let mut records = std::vec::Vec::new();
        let mut iter = DeframerIter::new(&mut input);

        while let Some(message) = iter.next() {
            let plain = message.unwrap().into_plain_message();
            records.push((
                plain.version,
                locator.locate(plain.payload),
                iter.bytes_consumed(),
            ));
        }

        for (version, payload, end) in records {
            hs.input_message(version, payload, &mut input, end).unwrap();
        }

        let mut iter = hs.iter(&input);
        for _ in 0..4 {
            let (msg, discard) = iter.next().unwrap();
            assert_eq!(msg.typ, ContentType::Handshake);
            assert_eq!(discard, 0);
        }
        let (msg, discard) = iter.next().unwrap();
        assert_eq!(msg.typ, ContentType::Handshake);
        assert_eq!(discard, 4280);
        assert!(input[discard..].is_empty());
    }

    #[test]
    fn validates_an_entire_packed_flight_before_returning_a_message() {
        let mut input = [0x21, 0, 0, 0, 0x21, 1, 0, 0];
        let mut hs = HandshakeDeframer::default();
        assert_eq!(
            add_bytes(&mut hs, &mut input, 0..8),
            Err(InvalidMessage::HandshakePayloadTooLarge),
        );
        assert!(!hs.has_message_ready());
    }

    #[test]
    fn packed_messages_share_fixed_metadata_and_only_the_last_discards_wire() {
        let mut input = [0u8; 1024];
        let mut hs = HandshakeDeframer::default();
        let len = input.len();
        add_bytes(&mut hs, &mut input, 0..len).unwrap();
        let mut iter = hs.iter(&input);
        for n in 1..=256 {
            let (msg, discard) = iter.next().unwrap();
            assert_eq!(msg.payload, &[0, 0, 0, 0]);
            assert_eq!(discard, if n == 256 { len } else { 0 });
        }
        assert!(iter.next().is_none());
        assert!(!hs.is_active());
    }
}
