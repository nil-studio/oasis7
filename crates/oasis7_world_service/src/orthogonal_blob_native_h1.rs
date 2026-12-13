use super::*;
use crate::orthogonal_blob_read_http::{H1Carrier, H1Slot, no_extra};
use std::{
    io::{Read, Write},
    time::Duration,
};

// No generic Write implementation on SlotTraffic. Only a negotiated H1
// request can use this adapter, and a partial write poisons the carrier.
pub(crate) struct NativeH1<'io, 'socket>(SlotTraffic<'io, 'socket>);

impl<'io, 'socket> SlotTraffic<'io, 'socket> {
    pub(crate) fn into_h1(self) -> Result<(NativeH1<'io, 'socket>, H1Slot<'io>), u16> {
        if self.protocol() != NegotiatedHttp::H1 || self.head_started {
            return Err(400);
        }
        let slot = self.slot;
        Ok((NativeH1(self), H1Slot::Native(slot)))
    }
}
impl NativeH1<'_, '_> {
    pub(crate) fn close(self) -> io::Result<()> {
        self.0.close()
    }
}
impl Read for NativeH1<'_, '_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.0.read(bytes)
    }
}
impl Write for NativeH1<'_, '_> {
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
impl H1Carrier for NativeH1<'_, '_> {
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
        self.0.read_http_head(origins, true, cors)
    }
    fn check_end(&mut self) -> Result<(), u16> {
        if !matches!(self.0.state, InputState::Open) {
            return Err(400);
        }
        no_extra(self.0.input)
    }
    fn deadline_mut(&mut self) -> &mut Instant {
        &mut self.0.input.deadline
    }
    fn remaining(&self) -> io::Result<Duration> {
        self.0.input.remaining()
    }
}
