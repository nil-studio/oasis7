//! Paid TLS record input for the staged Linux Native carrier.
use super::{Admission, HeaderBytes, Timed};
use bounded_rustls::{
    ContentType, InvalidMessage, ServerConfig,
    server::{
        PreparedRingClientHello, RING_SERVER_FLIGHT_BUFFER_BYTES, ResolvesServerCert,
        RingHandshakeAcceptError, RingServerAllocation, RingTls13ServerConnection,
        RingTls13ServerProfile,
    },
    unbuffered::{CLIENT_HELLO_EXTENSION_BITMAP_BYTES, TLS_RECORD_HEADER_BYTES, record_wire_len},
};
use client_hello::{ClientHelloCursor, ClientHelloFragment};
use std::{
    io::{self, Read},
    ops::{Deref, DerefMut},
    sync::Arc,
};

#[path = "orthogonal_blob_tls13_client_hello.rs"]
pub(crate) mod client_hello;
#[path = "orthogonal_blob_tls13_native_owner.rs"]
pub(crate) mod native_owner;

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

#[derive(Debug)]
pub(crate) enum RingClientHelloReadError {
    Record(RecordReadError),
    Tls(bounded_rustls::Error),
    UnexpectedRecord(ContentType),
    State,
}

impl From<RecordReadError> for RingClientHelloReadError {
    fn from(error: RecordReadError) -> Self {
        Self::Record(error)
    }
}

impl From<bounded_rustls::Error> for RingClientHelloReadError {
    fn from(error: bounded_rustls::Error) -> Self {
        Self::Tls(error)
    }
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
        read_pre_client_hello_record(input, admission)
    }
}

/// Hand off the initial plaintext ClientHello to the caller's Ring engine.
/// Only invoke this when that engine expects an initial ClientHello; the
/// caller separately admits Ring state and the following flight. Any error
/// is terminal to this handoff. Success leaves the next TLS record unread.
pub(crate) fn prepare_initial_ring_client_hello<'connection, 'profile>(
    input: &mut Timed<'_>,
    admission: &Admission<'_>,
    connection: &'connection mut RingTls13ServerConnection<'profile>,
) -> Result<PreparedRingClientHello<'connection, 'profile>, RingClientHelloReadError> {
    input.remaining().map_err(RecordReadError::Io)?;
    // Use the admitted slot for both exact native duplicate bitmaps. The
    // input records borrow a separate bounded window from this same slot.
    const BITMAP: usize = CLIENT_HELLO_EXTENSION_BITMAP_BYTES;
    let mut backing = admission
        .buffer(2 * BITMAP)
        .map_err(|_| RecordReadError::Storage)?;
    backing
        .extend_zeroed(2 * BITMAP)
        .map_err(|_| RecordReadError::Storage)?;
    let (extensions, groups) = backing.split_at_mut(BITMAP);
    let mut start = Some((
        connection,
        <&mut [u8; BITMAP]>::try_from(extensions).map_err(|_| RingClientHelloReadError::State)?,
        <&mut [u8; BITMAP]>::try_from(groups).map_err(|_| RingClientHelloReadError::State)?,
    ));
    let mut parser = None;
    let mut cursor = ClientHelloCursor::new();
    let mut aligned = true;
    loop {
        let mut record = match read_pre_client_hello_record(input, admission)? {
            Some(PreClientHelloRecord::Handshake(record)) => record,
            Some(PreClientHelloRecord::Other(other)) => {
                cursor.check_unrelated_record()?;
                return Err(RingClientHelloReadError::UnexpectedRecord(
                    other.content_type(),
                ));
            }
            None => return Err(RecordReadError::Io(io::ErrorKind::UnexpectedEof.into()).into()),
        };
        while let Some(chunk) = record.read_next()? {
            match cursor.push_window(chunk)? {
                ClientHelloFragment::HeaderPending => {}
                ClientHelloFragment::Handshake {
                    header,
                    body,
                    following,
                } => {
                    if let Some(header) = header {
                        let (connection, extensions, groups) =
                            start.take().ok_or(RingClientHelloReadError::State)?;
                        parser = Some(connection.start_client_hello(
                            &header.encoded,
                            extensions,
                            groups,
                        )?);
                    }
                    parser
                        .as_mut()
                        .ok_or(RingClientHelloReadError::State)?
                        .push(body)
                        .map_err(bounded_rustls::Error::InvalidMessage)?;
                    aligned &= following.is_none_or(<[u8]>::is_empty);
                }
                ClientHelloFragment::Following(bytes) => aligned &= bytes.is_empty(),
                ClientHelloFragment::UnconsumedRecord(_) => {
                    return Err(RingClientHelloReadError::State);
                }
            }
        }
        if cursor.record_checked() {
            // The Prepared value retains only native state, not this
            // read window or either caller-owned bitmap.
            return Ok(parser
                .ok_or(RingClientHelloReadError::State)?
                .prepare(aligned));
        }
    }
}

#[derive(Debug)]
pub(crate) enum InitialRingServerFlightError {
    Start(bounded_rustls::Error),
    ClientHello(RingClientHelloReadError),
    OutputStorage,
    Accept(RingHandshakeAcceptError),
}

/// Sends the first native TLS flight on an already admitted socket. The
/// caller owns the connection-side allocator and its lifetime; this carrier
/// only admits the transient wire buffers from the header slot. An error
/// drops the connection, and the caller must close the socket, never retry.
/// Success still requires processing the peer's remaining handshake.
pub(crate) fn send_initial_ring_server_flight<'profile>(
    transport: &mut Timed<'_>,
    admission: &Admission<'_>,
    profile: &'profile RingTls13ServerProfile,
    connection_allocator: Arc<dyn RingServerAllocation>,
) -> Result<RingTls13ServerConnection<'profile>, InitialRingServerFlightError> {
    let mut connection = profile
        .start_funded(Arc::clone(&connection_allocator))
        .map_err(InitialRingServerFlightError::Start)?;
    let prepared = prepare_initial_ring_client_hello(transport, admission, &mut connection)
        .map_err(InitialRingServerFlightError::ClientHello)?;
    // Prepared does not borrow the transport window or bitmaps. The larger flight
    // window now reuses their slot, without exposing an unbounded Write sink.
    let mut output = admission
        .buffer(RING_SERVER_FLIGHT_BUFFER_BYTES)
        .map_err(|_| InitialRingServerFlightError::OutputStorage)?;
    output
        .extend_zeroed(RING_SERVER_FLIGHT_BUFFER_BYTES)
        .map_err(|_| InitialRingServerFlightError::OutputStorage)?;
    let record = (&mut *output)
        .try_into()
        .map_err(|_| InitialRingServerFlightError::OutputStorage)?;
    prepared
        .accept_streamed_with_record_backing(record, transport, connection_allocator)
        .map_err(InitialRingServerFlightError::Accept)?;
    Ok(connection)
}

/// Complete an accepted server flight using its original connection and deadline.
/// A retry flight must receive its next ClientHello before entering this path.
/// On failure the caller must close the socket. No partially read state escapes.
pub(crate) fn finish_ring_handshake<'profile>(
    mut connection: RingTls13ServerConnection<'profile>,
    transport: &mut Timed<'_>,
    admission: &Admission<'_>,
) -> Result<RingTls13ServerConnection<'profile>, RingClientHelloReadError> {
    {
        let mut finished = connection.client_finished()?;
        loop {
            let pending = PendingTls13Record::next(transport)?
                .ok_or_else(|| RecordReadError::Io(io::ErrorKind::UnexpectedEof.into()))?;
            let mut wire = pending.read_whole_with_prefix(admission, finished.prefix_len())?;
            if finished.process_record(&mut wire)? {
                break;
            }
        }
    }
    transport.remaining().map_err(RecordReadError::Io)?;
    Ok(connection)
}

fn read_pre_client_hello_record<'read, 'socket, 'slot>(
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
        self.read_whole_with_prefix(admission, 0)
    }

    fn read_whole_with_prefix<'slot>(
        self,
        admission: &'slot Admission<'_>,
        prefix: usize,
    ) -> Result<Tls13WireRecord<'slot>, RecordReadError> {
        let capacity = self
            .wire_len
            .checked_add(prefix)
            .ok_or(RecordReadError::Storage)?;
        let mut bytes = self.paid_bytes(capacity, admission)?;
        let wire = &mut bytes[prefix..];
        wire[..TLS_RECORD_HEADER_BYTES].copy_from_slice(&self.header);
        self.input
            .read_exact(&mut wire[TLS_RECORD_HEADER_BYTES..])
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
