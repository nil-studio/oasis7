use super::*;
use crate::orthogonal_blob_read_http::{H1Carrier, H1Slot};
use std::{
    io::{Read, Write},
    time::Duration,
};

// No generic Write implementation on SlotTraffic. Only a negotiated H1
// request can use this adapter, and a partial write poisons the carrier.
pub(crate) struct NativeH1<'io, 'socket, 'host>(
    SlotTraffic<'io, 'socket>,
    &'host str,
    // Drop the TLS owner before returning the last phase account.
    Option<read_phase::CarrierPhase<'io>>,
);

impl<'io, 'socket> SlotTraffic<'io, 'socket> {
    pub(crate) fn into_h1(
        self,
        authority: &str,
    ) -> Result<(NativeH1<'io, 'socket, '_>, H1Slot<'io>), u16> {
        if self.protocol() != NegotiatedHttp::H1 || self.head_started {
            return Err(400);
        }
        let slot = self.slot;
        Ok((NativeH1(self, authority, None), H1Slot::Native(slot)))
    }
}
impl NativeH1<'_, '_, '_> {
    pub(crate) fn close(self) -> io::Result<()> {
        self.0.close()
    }
}
impl Read for NativeH1<'_, '_, '_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.0.read(bytes)
    }
}
impl Write for NativeH1<'_, '_, '_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        for chunk in bytes.chunks(REPLY_CHUNK) {
            if let Err(error) = self.0.send_record(Some(chunk)) {
                self.0.state = InputState::Failed;
                return Err(error);
            }
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.input.flush()
    }
}
impl H1Carrier for NativeH1<'_, '_, '_> {
    fn head<'a, 'origin>(
        &mut self,
        slot: &'a Admission<'_>,
        origins: &'origin [String],
        cors: &mut CorsHeaders<'origin>,
    ) -> Result<(Head, AuthorityPayloads<'a>), u16>
    where
        Self: 'a,
    {
        if !std::ptr::eq(slot, self.0.slot) {
            return Err(503);
        }
        let (head, payloads) = self.0.read_http_head(origins, true, cors)?;
        self.0.input.remaining().map_err(|_| 408_u16)?;
        self.0.input.head_deadline = None;
        if !head.fields.host_matches(self.1) {
            return Err(421);
        }
        Ok((head, payloads))
    }
    fn begin_download(
        &mut self,
        account: Account,
        metadata: &mut crate::orthogonal_blob_read_http::HeaderBytes<'_>,
    ) -> io::Result<()> {
        if self.2.is_some() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.2 = Some(self.0.promote_h1(account, Some(metadata))?);
        Ok(())
    }

    fn begin_upload(
        &mut self,
        upload: &mut crate::orthogonal_blob::BlobUpload<'_>,
    ) -> Result<(), u16> {
        if self.2.is_some() {
            return Err(400);
        }
        let account = upload.carrier_account().map_err(|_| 503_u16)?;
        self.2 = Some(self.0.promote_h1(account, None).map_err(|_| 503_u16)?);
        Ok(())
    }
    fn check_end(&mut self) -> Result<(), u16> {
        // Peek only to decide whether to begin another record. Once started,
        // authenticate it under the same absolute deadline and header slot.
        loop {
            match self.0.state {
                InputState::Buffered(..) | InputState::Failed => return Err(400),
                InputState::PeerClosed => return Ok(()),
                InputState::Open => {}
            }
            self.0.input.remaining().map_err(|_| 408_u16)?;
            if self.0.traffic.prefix_len() == 0 {
                let socket = &self.0.input.socket;
                socket.set_nonblocking(true).map_err(|_| 503_u16)?;
                let ready = socket.peek(&mut [0]);
                socket.set_nonblocking(false).map_err(|_| 503_u16)?;
                match ready {
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(()),
                    Ok(0) | Err(_) => return Err(400),
                    Ok(_) => {}
                }
            }
            self.0.receive_one().map_err(|error| match error.kind() {
                io::ErrorKind::OutOfMemory => 503_u16,
                io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => 408,
                _ => 400,
            })?;
        }
    }
    fn deadline_mut(&mut self) -> &mut Instant {
        &mut self.0.input.deadline
    }
    fn remaining(&self) -> io::Result<Duration> {
        self.0.input.remaining()
    }
}
