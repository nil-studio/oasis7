//! Paid TLS record input for the staged Linux Native carrier.
use super::{Admission, HeaderBytes, Timed};
use bounded_rustls::{
    InvalidMessage, ServerConfig,
    server::ResolvesServerCert,
    unbuffered::{TLS_RECORD_HEADER_BYTES, record_wire_len},
};
use std::{
    io::{self, Read},
    ops::{Deref, DerefMut},
    sync::Arc,
};

// RFC 8446 section 5.2: the TLSCiphertext length excludes the record header.
pub(crate) const TLS13_MAX_WIRE_RECORD: usize = TLS_RECORD_HEADER_BYTES + (1 << 14) + 256;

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

        let mut bytes = admission
            .buffer(wire_len)
            .map_err(|_| RecordReadError::Storage)?;
        bytes
            .extend_zeroed(wire_len)
            .map_err(|_| RecordReadError::Storage)?;
        bytes[..TLS_RECORD_HEADER_BYTES].copy_from_slice(&header);
        input
            .read_exact(&mut bytes[TLS_RECORD_HEADER_BYTES..])
            .map_err(RecordReadError::Io)?;
        input.remaining().map_err(RecordReadError::Io)?;
        Ok(Some(Tls13WireRecord(bytes)))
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
