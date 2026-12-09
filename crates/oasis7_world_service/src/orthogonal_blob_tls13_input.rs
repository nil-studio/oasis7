//! Paid TLS record input for the staged Linux Native carrier.
use super::{Admission, HeaderBytes, Timed};
use bounded_rustls::{
    ContentType, InvalidMessage, ServerConfig,
    server::ResolvesServerCert,
    unbuffered::{TLS_RECORD_HEADER_BYTES, record_wire_len},
};
use std::{
    io::{self, Read},
    ops::{Deref, DerefMut},
    sync::Arc,
};

#[path = "orthogonal_blob_tls13_client_hello.rs"]
pub(crate) mod client_hello;

// RFC 8446 section 5.2: the TLSCiphertext length excludes the record header.
pub(crate) const TLS13_MAX_WIRE_RECORD: usize = TLS_RECORD_HEADER_BYTES + (1 << 14) + 256;
pub(crate) const PLAINTEXT_HANDSHAKE_READ_WINDOW: usize = 1024;

#[derive(Debug)]
pub(crate) enum RecordReadError {
    Io(io::Error),
    Header(InvalidMessage),
    Oversized { wire_len: usize },
    Storage,
}

/// The tighter ceiling belongs to a server configured only for TLS 1.3.
/// A legacy_version in the record header establishes no such profile.
pub(crate) struct Tls13ServerProfile {
    config: Arc<ServerConfig>,
}

impl Tls13ServerProfile {
    pub(crate) fn new(
        resolver: Arc<dyn ResolvesServerCert>,
    ) -> Result<Self, bounded_rustls::Error> {
        let config = ServerConfig::builder_with_provider(Arc::new(
            bounded_rustls::crypto::ring::default_provider(),
        ))
        .with_protocol_versions(&[&bounded_rustls::version::TLS13])?
        .with_no_client_auth()
        .with_cert_resolver(resolver);
        Ok(Self {
            config: Arc::new(config),
        })
    }

    /// This test builds native state independently of the paid record owner.
    #[cfg(test)]
    pub(crate) fn new_connection(
        &self,
    ) -> Result<bounded_rustls::server::UnbufferedServerConnection, bounded_rustls::Error> {
        bounded_rustls::server::UnbufferedServerConnection::new(Arc::clone(&self.config))
    }

    /// Reads exactly one complete record. Clean EOF before its first byte
    /// is distinct from a truncated header or body, which is an IO error.
    pub(crate) fn read_record<'slot>(
        &self,
        input: &mut Timed<'_>,
        admission: &'slot Admission<'_>,
    ) -> Result<Option<Tls13WireRecord<'slot>>, RecordReadError> {
        PendingTls13Record::next(input)?
            .map(|record| record.read_whole(admission))
            .transpose()
    }

    /// Before ClientHello, only outer Handshake records use the short window.
    /// Other records are returned at the first unread body byte.
    pub(crate) fn read_pre_client_hello<'read, 'socket, 'slot>(
        &self,
        input: &'read mut Timed<'socket>,
        admission: &'slot Admission<'_>,
    ) -> Result<Option<PreClientHelloRecord<'read, 'socket, 'slot>>, RecordReadError> {
        let Some(record) = PendingTls13Record::next(input)? else {
            return Ok(None);
        };
        if record.content_type() != ContentType::Handshake {
            return Ok(Some(PreClientHelloRecord::Other(record)));
        }
        let remaining = record.wire_len - TLS_RECORD_HEADER_BYTES;
        let capacity = remaining.min(PLAINTEXT_HANDSHAKE_READ_WINDOW);
        let bytes = record.paid_bytes(capacity, admission)?;
        Ok(Some(PreClientHelloRecord::Handshake(
            PlaintextHandshakeRecord {
                record,
                remaining,
                bytes,
                failed: None,
            },
        )))
    }
}

pub(crate) enum PreClientHelloRecord<'read, 'socket, 'slot> {
    Handshake(PlaintextHandshakeRecord<'read, 'socket, 'slot>),
    Other(PendingTls13Record<'read, 'socket>),
}

/// A validated header holding its socket at the first unread body byte.
/// Only continue to the next record after consuming this one's body.
pub(crate) struct PendingTls13Record<'read, 'socket> {
    input: &'read mut Timed<'socket>,
    header: [u8; TLS_RECORD_HEADER_BYTES],
    wire_len: usize,
}

impl<'read, 'socket> PendingTls13Record<'read, 'socket> {
    fn next(input: &'read mut Timed<'socket>) -> Result<Option<Self>, RecordReadError> {
        let mut header = [0; TLS_RECORD_HEADER_BYTES];
        let count = loop {
            match input.read(&mut header) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                result => break result.map_err(RecordReadError::Io)?,
            }
        };
        if count == 0 {
            return Ok(None);
        }
        input
            .read_exact(&mut header[count..])
            .map_err(RecordReadError::Io)?;
        let wire_len = record_wire_len(&header)
            .map_err(RecordReadError::Header)?
            .ok_or_else(|| RecordReadError::Io(io::ErrorKind::InvalidData.into()))?;
        if wire_len > TLS13_MAX_WIRE_RECORD {
            return Err(RecordReadError::Oversized { wire_len });
        }
        input.remaining().map_err(RecordReadError::Io)?;
        Ok(Some(Self {
            input,
            header,
            wire_len,
        }))
    }

    pub(crate) fn content_type(&self) -> ContentType {
        ContentType::from(self.header[0])
    }

    fn paid_bytes<'slot>(
        &self,
        capacity: usize,
        admission: &'slot Admission<'_>,
    ) -> Result<HeaderBytes<'slot>, RecordReadError> {
        self.input.remaining().map_err(RecordReadError::Io)?;
        let mut bytes = admission
            .buffer(capacity)
            .map_err(|_| RecordReadError::Storage)?;
        bytes
            .extend_zeroed(capacity)
            .map_err(|_| RecordReadError::Storage)?;
        Ok(bytes)
    }

    pub(crate) fn read_whole<'slot>(
        self,
        admission: &'slot Admission<'_>,
    ) -> Result<Tls13WireRecord<'slot>, RecordReadError> {
        let mut bytes = self.paid_bytes(self.wire_len, admission)?;
        bytes[..TLS_RECORD_HEADER_BYTES].copy_from_slice(&self.header);
        self.input
            .read_exact(&mut bytes[TLS_RECORD_HEADER_BYTES..])
            .map_err(RecordReadError::Io)?;
        self.input.remaining().map_err(RecordReadError::Io)?;
        Ok(Tls13WireRecord(bytes))
    }
}

pub(crate) struct PlaintextHandshakeRecord<'read, 'socket, 'slot> {
    record: PendingTls13Record<'read, 'socket>,
    remaining: usize,
    bytes: HeaderBytes<'slot>,
    failed: Option<io::ErrorKind>,
}

pub(crate) struct PlaintextHandshakeChunk<'a> {
    payload: &'a [u8],
    legacy_record_version: [u8; 2],
    record_end: bool,
}

impl PlaintextHandshakeRecord<'_, '_, '_> {
    /// Borrows the same paid window until the next read. An IO error is terminal.
    pub(crate) fn read_next(
        &mut self,
    ) -> Result<Option<PlaintextHandshakeChunk<'_>>, RecordReadError> {
        if let Some(kind) = self.failed {
            return Err(RecordReadError::Io(kind.into()));
        }
        if self.remaining == 0 {
            return Ok(None);
        }
        let count = self.remaining.min(self.bytes.len());
        let read = self
            .record
            .input
            .read_exact(&mut self.bytes[..count])
            .and_then(|()| self.record.input.remaining());
        if let Err(error) = read {
            self.failed = Some(error.kind());
            return Err(RecordReadError::Io(error));
        }
        self.remaining -= count;
        Ok(Some(PlaintextHandshakeChunk {
            payload: &self.bytes[..count],
            legacy_record_version: [self.record.header[1], self.record.header[2]],
            record_end: self.remaining == 0,
        }))
    }
}

/// Ciphertext backed by the exact Ordinary slot lease. Rustls can later
/// borrow these bytes in place while this owner and the slot remain live.
pub(crate) struct Tls13WireRecord<'slot>(HeaderBytes<'slot>);

impl Deref for Tls13WireRecord<'_> {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.0
    }
}

impl DerefMut for Tls13WireRecord<'_> {
    fn deref_mut(&mut self) -> &mut [u8] {
        &mut self.0
    }
}
