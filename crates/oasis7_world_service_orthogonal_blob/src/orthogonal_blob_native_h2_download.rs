//! GET bytes stay provisional until verified completion and the last live
//! authority check. No socket wait holds a borrowed World or copies a chunk.
use super::*;
use crate::orthogonal_blob_read_http::{
    self as read, AuthorizedBlobRead, BlobError, BlobReadHttp, CurrentWorld, HeaderBytes,
    OrdinaryPhase, PreparedRead, ReadTransportSink,
};

impl<C: CurrentWorld> BlobReadHttp<'_, C> {
    pub(crate) fn serve_h2_read(
        &self,
        request: read::Request<'_>,
        completed: CompletedBody<'_, '_>,
        origin: Option<&str>,
    ) -> read::Result<()> {
        let PreparedRead {
            token,
            expected,
            tick,
        } = self.authorize_read(request)?;
        // The original request buffers have been released. Keep only the
        // signed bytes in the corresponding startup-paid header account.
        let slot = completed.headers.opening.traffic.slot;
        let metadata = expected
            .sign_with_backing(tick, self.signer, |length| {
                let mut bytes = slot
                    .buffer(length)
                    .map_err(|_| "download header capacity")?;
                bytes
                    .extend_zeroed(length)
                    .map_err(|_| "download metadata capacity")?;
                Ok(bytes)
            })
            .map_err(|_| 503_u16)?;
        drop(expected);
        let mut sink = Download {
            slot,
            connection: Some(completed),
            metadata: Some(metadata),
            origin,
            owner: self,
            token: &token,
            remaining: token.request().byte_len as usize,
            denied: false,
        };
        let result = self
            .provider
            .read_transport_sink(self.current, &token, &mut sink);
        if sink.denied {
            return Err(403);
        }
        result.map(|_| ()).map_err(read::storage)
    }
}

struct Download<'io, 'socket, 'a, 'world, C> {
    slot: &'io read::Admission<'io>,
    connection: Option<CompletedBody<'io, 'socket>>,
    metadata: Option<HeaderBytes<'io>>,
    origin: Option<&'a str>,
    owner: &'a BlobReadHttp<'world, C>,
    token: &'a AuthorizedBlobRead,
    remaining: usize,
    denied: bool,
}

impl<C: CurrentWorld> Download<'_, '_, '_, '_, C> {
    fn refresh(&mut self) -> io::Result<()> {
        let result = self.owner.current.with_current(|world| {
            if world.identity() != self.owner.provider.identity() {
                return Err(BlobError::Authority("download world changed".into()));
            }
            world
                .refresh_blob_read(self.token)
                .map_err(BlobError::Authority)
        });
        result.map_err(|_| {
            self.denied = true;
            io::ErrorKind::PermissionDenied.into()
        })
    }
}

impl<C: CurrentWorld> ReadTransportSink for Download<'_, '_, '_, '_, C> {
    fn begin_phase(&mut self, phase: &mut OrdinaryPhase) -> io::Result<()> {
        // 24 KiB header arena, 4 KiB HPACK and room for account control.
        let account = self.owner.provider.phase_account(phase, 32 * 1024)?;
        self.connection
            .as_mut()
            .ok_or(io::ErrorKind::InvalidData)?
            .promote_read(
                self.metadata.as_mut().ok_or(io::ErrorKind::InvalidData)?,
                account,
            )
    }

    fn part(&mut self, mut bytes: &[u8]) -> io::Result<()> {
        let invalid = io::ErrorKind::InvalidData;
        if bytes.is_empty() {
            return Ok(());
        }
        self.remaining = self.remaining.checked_sub(bytes.len()).ok_or(invalid)?;
        let mut connection = self.connection.take().ok_or(invalid)?;
        let stream = NonZeroU32::new(connection.headers.stream).ok_or(invalid)?;
        if let Some(metadata) = self.metadata.take() {
            connection = connection.poll_reply(Until::BufferedDrained)?;
            self.refresh()?;
            let mut prefix = [0u8; 704];
            let len = metadata_prefix(&mut prefix, self.origin, metadata.len())?;
            let head = encode_response_head(stream, len + 2 * metadata.len(), false)
                .map_err(|_| invalid)?;
            let mut traffic = connection
                .headers
                .opening
                .traffic
                .write_application(&head)?
                .write_application(&prefix[..len])?;
            let mut hex = [0; 1024];
            for input in metadata.chunks(512) {
                let output = &mut hex[..2 * input.len()];
                hex::encode_to_slice(input, output).map_err(|_| invalid)?;
                traffic = traffic.write_application(output)?;
            }
            connection.headers.opening.traffic = traffic;
        }
        while !bytes.is_empty() {
            connection = connection.poll_reply(Until::Credit)?;
            // Waiting for either window can outlive a certificate or revocation.
            self.refresh()?;
            let window = &mut connection.headers.opening.connection;
            let count = bytes
                .len()
                .min(16 * 1024)
                .min(window.available().min(connection.send.available()) as usize);
            let header =
                DataFrameHeader::encode_unpadded(stream, count, false).map_err(|_| invalid)?;
            let debit =
                SendWindow::stage_data(window, &mut connection.send, count).map_err(|_| invalid)?;
            connection.headers.opening.traffic = connection
                .headers
                .opening
                .traffic
                .write_application(&header)?
                .write_application(&bytes[..count])?;
            debit.commit();
            bytes = &bytes[count..];
        }
        self.connection = Some(connection);
        Ok(())
    }

    fn finish(&mut self) -> io::Result<()> {
        let invalid = io::ErrorKind::InvalidData;
        if self.remaining != 0 || self.metadata.is_some() {
            return Err(invalid.into());
        }
        let connection = self
            .connection
            .take()
            .ok_or(invalid)?
            .poll_reply(Until::BufferedDrained)?;
        self.refresh()?;
        let stream = NonZeroU32::new(connection.headers.stream).ok_or(invalid)?;
        // A zero-length END_STREAM never needs window credit.
        let header = DataFrameHeader::encode_unpadded(stream, 0, true).map_err(|_| invalid)?;
        connection
            .headers
            .opening
            .traffic
            .write_application(&header)?
            .send_control(ControlFrame::GoAway {
                last_stream_id: stream.get(),
                reason: bounded_h2::Reason::NO_ERROR,
            })?
            .close()
    }

    fn abort(&mut self) {
        drop(self.metadata.take());
        drop(self.connection.take());
        self.slot.finish_phase();
    }
}

fn metadata_prefix(output: &mut [u8], origin: Option<&str>, bytes: usize) -> io::Result<usize> {
    if !(1..=oasis7_client_api::orthogonal_blob_read::MAX_METADATA_BYTES).contains(&bytes) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut block = io::Cursor::new(output);
    block.write_all(b"\x88\x0f\x10\x18application/octet-stream")?;
    cors(&mut block, origin)?;
    let name = b"x-oasis7-blob-metadata";
    let expose = b"access-control-expose-headers";
    block.write_all(&[0, expose.len() as u8])?;
    block.write_all(expose)?;
    block.write_all(&[name.len() as u8])?;
    block.write_all(name)?;
    block.write_all(&[0, name.len() as u8])?;
    block.write_all(name)?;
    let mut length = 2 * bytes;
    if length >= 127 {
        block.write_all(&[127])?;
        length -= 127;
        while length >= 128 {
            block.write_all(&[(length as u8 & 127) | 128])?;
            length >>= 7;
        }
    }
    block.write_all(&[length as u8])?;
    Ok(block.position() as usize)
}
