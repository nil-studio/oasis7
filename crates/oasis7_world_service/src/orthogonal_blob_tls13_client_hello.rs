//! Framing for one plaintext handshake message at the ClientHello boundary.
use super::{PlaintextHandshakeChunk, Tls13WireRecord};
use bounded_rustls::{
    ContentType, Error, InvalidMessage, PeerMisbehaved, unbuffered::TLS_RECORD_HEADER_BYTES,
};
use std::io;

const HANDSHAKE_HEADER_BYTES: usize = 4;

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct HandshakeHeader {
    pub(crate) encoded: [u8; HANDSHAKE_HEADER_BYTES],
    pub(crate) legacy_record_version: [u8; 2],
}

#[derive(Debug)]
pub(crate) enum ClientHelloFragment<'record> {
    HeaderPending,
    Handshake {
        /// The complete header is yielded once. Its type and the body are
        /// interpreted by the ClientHello parser.
        header: Option<HandshakeHeader>,
        body: &'record [u8],
        /// Bytes after the message in the current chunk. The containing record
        /// is fully checked only once [`ClientHelloCursor::record_checked`] is true.
        following: Option<&'record [u8]>,
    },
    Following(&'record [u8]),
    UnconsumedRecord(&'record [u8]),
}

/// Holds only framing state between records. A returned body segment borrows
/// the current paid record, which can be released before reading the next one.
pub(crate) struct ClientHelloCursor {
    state: State,
}

enum State {
    Header {
        encoded: [u8; HANDSHAKE_HEADER_BYTES],
        filled: u8,
        legacy_record_version: [u8; 2],
    },
    Body(u16),
    Following(FollowingHandshake),
    Complete,
    Failed(Error),
}

#[derive(Default)]
struct FollowingHandshake {
    header: [u8; HANDSHAKE_HEADER_BYTES],
    filled: u8,
    remaining: u16,
}

impl FollowingHandshake {
    fn check(&mut self, mut payload: &[u8]) -> Result<(), InvalidMessage> {
        while !payload.is_empty() {
            if self.remaining != 0 {
                let count = usize::from(self.remaining).min(payload.len());
                payload = &payload[count..];
                self.remaining -= count as u16;
                continue;
            }
            let filled = usize::from(self.filled);
            let count = payload.len().min(HANDSHAKE_HEADER_BYTES - filled);
            let (prefix, rest) = payload.split_at(count);
            let end = filled + count;
            self.header[filled..end].copy_from_slice(prefix);
            payload = rest;
            if end == HANDSHAKE_HEADER_BYTES {
                self.remaining = handshake_body_len(&self.header)?;
                self.filled = 0;
            } else {
                self.filled = end as u8;
            }
        }
        Ok(())
    }
}

impl ClientHelloCursor {
    pub(crate) fn new() -> Self {
        Self {
            state: State::Header {
                encoded: [0; HANDSHAKE_HEADER_BYTES],
                filled: 0,
                legacy_record_version: [0; 2],
            },
        }
    }

    pub(crate) fn push<'record>(
        &mut self,
        record: &'record Tls13WireRecord<'_>,
    ) -> Result<ClientHelloFragment<'record>, Error> {
        if self.record_checked() {
            return Ok(ClientHelloFragment::UnconsumedRecord(record));
        }
        if ContentType::from(record[0]) != ContentType::Handshake {
            self.check_unrelated_record()?;
            return Ok(ClientHelloFragment::UnconsumedRecord(record));
        }
        self.push_handshake(
            &record[TLS_RECORD_HEADER_BYTES..],
            [record[1], record[2]],
            true,
        )
    }

    /// Checks a non-handshake header before its body needs any backing.
    pub(crate) fn check_unrelated_record(&mut self) -> Result<(), Error> {
        match self.state {
            State::Header { filled: 0, .. } | State::Complete => Ok(()),
            State::Failed(ref error) => Err(error.clone()),
            _ => {
                let error =
                    Error::PeerMisbehaved(PeerMisbehaved::MessageInterleavedWithHandshakeMessage);
                self.state = State::Failed(error.clone());
                Err(error)
            }
        }
    }

    pub(crate) fn push_window<'record>(
        &mut self,
        chunk: PlaintextHandshakeChunk<'record>,
    ) -> Result<ClientHelloFragment<'record>, Error> {
        self.push_handshake(chunk.payload, chunk.legacy_record_version, chunk.record_end)
    }

    fn push_handshake<'record>(
        &mut self,
        payload: &'record [u8],
        version: [u8; 2],
        record_end: bool,
    ) -> Result<ClientHelloFragment<'record>, Error> {
        let result = self.advance_handshake(payload, version, record_end);
        if let Err(error) = &result {
            self.state = State::Failed(error.clone());
        }
        result
    }

    fn advance_handshake<'record>(
        &mut self,
        payload: &'record [u8],
        version: [u8; 2],
        record_end: bool,
    ) -> Result<ClientHelloFragment<'record>, Error> {
        match self.state {
            State::Failed(ref error) => Err(error.clone()),
            State::Complete => Ok(ClientHelloFragment::Following(payload)),
            State::Following(ref mut following) => {
                following.check(payload)?;
                if record_end {
                    self.state = State::Complete;
                }
                Ok(ClientHelloFragment::Following(payload))
            }
            State::Header {
                mut encoded,
                filled,
                mut legacy_record_version,
            } => {
                let filled = usize::from(filled);
                if filled == 0 {
                    legacy_record_version = version;
                }
                let count = payload.len().min(HANDSHAKE_HEADER_BYTES - filled);
                let (prefix, payload) = payload.split_at(count);
                let end = filled + count;
                encoded[filled..end].copy_from_slice(prefix);
                if end < HANDSHAKE_HEADER_BYTES {
                    self.state = State::Header {
                        encoded,
                        filled: end as u8,
                        legacy_record_version,
                    };
                    return Ok(ClientHelloFragment::HeaderPending);
                }
                let remaining = handshake_body_len(&encoded)?;
                self.take_body(
                    payload,
                    remaining,
                    Some(HandshakeHeader {
                        encoded,
                        legacy_record_version,
                    }),
                    record_end,
                )
            }
            State::Body(remaining) => self.take_body(payload, remaining, None, record_end),
        }
    }

    fn take_body<'record>(
        &mut self,
        payload: &'record [u8],
        remaining: u16,
        header: Option<HandshakeHeader>,
        record_end: bool,
    ) -> Result<ClientHelloFragment<'record>, Error> {
        let count = usize::from(remaining).min(payload.len());
        let (body, rest) = payload.split_at(count);
        let following = if count == usize::from(remaining) {
            // Rustls checks subsequent handshake lengths already present in
            // the record before yielding the first complete message.
            let mut following = FollowingHandshake::default();
            following.check(rest)?;
            self.state = if record_end {
                State::Complete
            } else {
                State::Following(following)
            };
            Some(rest)
        } else {
            self.state = State::Body(remaining - count as u16);
            None
        };
        Ok(ClientHelloFragment::Handshake {
            header,
            body,
            following,
        })
    }

    pub(crate) fn record_checked(&self) -> bool {
        matches!(self.state, State::Complete)
    }

    pub(crate) fn end_of_input(&self) -> io::Result<()> {
        if self.record_checked() {
            Ok(())
        } else {
            Err(io::ErrorKind::UnexpectedEof.into())
        }
    }
}

fn handshake_body_len(header: &[u8; HANDSHAKE_HEADER_BYTES]) -> Result<u16, InvalidMessage> {
    // The wire field is u24. The pinned Rustls deframer permits up to 0xffff.
    if header[1] != 0 {
        return Err(InvalidMessage::HandshakePayloadTooLarge);
    }
    Ok(u16::from_be_bytes([header[2], header[3]]))
}
