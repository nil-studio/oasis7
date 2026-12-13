//! Exchange the two HTTP/2 connection prefaces on negotiated application traffic.
use super::{NegotiatedHttp, SlotTraffic};
use bounded_h2::{
    Reason,
    unbuffered::{ControlFrame, FRAME_HEADER_BYTES, PeerSettings, SettingsBody},
};
use std::io::{self, Read};

const CLIENT_MAGIC: &[u8; 24] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";
const SETTINGS_ACK: [u8; FRAME_HEADER_BYTES] = [0, 0, 0, 4, 1, 0, 0, 0, 0];
const INITIAL_MAX_FRAME: usize = 16 * 1024;

impl SlotTraffic<'_, '_> {
    /// Admit one peer settings epoch. The next frame stays on this same
    /// stream even when it shared the final TLS record with the preface.
    pub(crate) fn open_http2(mut self) -> io::Result<(Self, PeerSettings)> {
        if self.protocol() != NegotiatedHttp::H2 || self.head_started {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.head_started = true;
        let mut local = [0; 15];
        let size = ControlFrame::SingleStreamSettings
            .encode(&mut local)
            .map_err(|_| io::ErrorKind::InvalidData)?;
        self = self.write_application(&local[..size])?;
        let mut magic = [0; CLIENT_MAGIC.len()];
        self.read_exact(&mut magic)?;
        if &magic != CLIENT_MAGIC {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let settings = match read_initial_settings(&mut self)? {
            Ok(settings) => settings,
            Err(reason) => {
                let mut wire = [0; 17];
                let length = ControlFrame::GoAway {
                    last_stream_id: 0,
                    reason,
                }
                .encode(&mut wire)
                .map_err(|_| io::ErrorKind::InvalidData)?;
                self.write_application(&wire[..length])?.close()?;
                return Err(io::ErrorKind::InvalidData.into());
            }
        };
        Ok((self.write_application(&SETTINGS_ACK)?, settings))
    }
}

fn read_initial_settings(input: &mut impl Read) -> io::Result<Result<PeerSettings, Reason>> {
    let mut header = [0; FRAME_HEADER_BYTES];
    input.read_exact(&mut header)?;
    let length = u32::from_be_bytes([0, header[0], header[1], header[2]]) as usize;
    let stream = u32::from_be_bytes([header[5], header[6], header[7], header[8]]) & 0x7fff_ffff;
    if header[3] != 4 || stream != 0 || header[4] & 1 != 0 {
        return Ok(Err(Reason::PROTOCOL_ERROR));
    }
    if length > INITIAL_MAX_FRAME || !length.is_multiple_of(6) {
        return Ok(Err(Reason::FRAME_SIZE_ERROR));
    }
    let mut body = SettingsBody::new(length, false).map_err(|_| io::ErrorKind::InvalidData)?;
    let mut entry = [0; 6];
    for _ in 0..length / entry.len() {
        input.read_exact(&mut entry)?;
        if entry[..2] == [0, 4] && entry[2] & 0x80 != 0 {
            return Ok(Err(Reason::FLOW_CONTROL_ERROR));
        }
        if body.feed(&entry).is_err() {
            return Ok(Err(Reason::PROTOCOL_ERROR));
        }
    }
    Ok(body.finish().map_err(|_| Reason::PROTOCOL_ERROR))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_frame_must_be_non_ack_connection_settings_with_complete_entries() {
        for (wire, reason) in [
            ([0, 0, 0, 4, 1, 0, 0, 0, 0], Reason::PROTOCOL_ERROR),
            ([0, 0, 0, 4, 0, 0, 0, 0, 1], Reason::PROTOCOL_ERROR),
            ([0, 0, 0, 1, 0, 0, 0, 0, 0], Reason::PROTOCOL_ERROR),
            ([0, 0, 5, 4, 0, 0, 0, 0, 0], Reason::FRAME_SIZE_ERROR),
            ([0, 64, 2, 4, 0, 0, 0, 0, 0], Reason::FRAME_SIZE_ERROR),
        ] {
            assert_eq!(
                read_initial_settings(&mut wire.as_slice())
                    .unwrap()
                    .unwrap_err(),
                reason
            );
        }
        let bad_window = [0, 0, 6, 4, 0, 0, 0, 0, 0, 0, 4, 128, 0, 0, 0];
        assert_eq!(
            read_initial_settings(&mut bad_window.as_slice())
                .unwrap()
                .unwrap_err(),
            Reason::FLOW_CONTROL_ERROR
        );
    }
}
