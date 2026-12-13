//! Exchange the two HTTP/2 connection prefaces on negotiated application traffic.
use super::{NegotiatedHttp, SlotTraffic};
use bounded_h2::{
    Reason,
    unbuffered::{
        ControlFrame, DEFAULT_SEND_WINDOW, FRAME_HEADER_BYTES, PeerSettings, SendWindow,
        SettingsBody, WindowUpdateHeader,
    },
};
use std::io::{self, Read};

const CLIENT_MAGIC: &[u8; 24] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";
const SETTINGS_ACK: [u8; FRAME_HEADER_BYTES] = [0, 0, 0, 4, 1, 0, 0, 0, 0];
const INITIAL_MAX_FRAME: usize = 16 * 1024;

pub(crate) struct H2Opening<'io, 'socket> {
    pub(crate) traffic: SlotTraffic<'io, 'socket>,
    pub(crate) connection: SendWindow,
    pub(crate) initial_window: u32,
    pub(crate) maximum_frame: u32,
    pub(crate) awaiting_ack: bool,
}

impl<'io, 'socket> SlotTraffic<'io, 'socket> {
    /// Admit one peer settings epoch. The next frame stays on this same
    /// stream even when it shared the final TLS record with the preface.
    pub(crate) fn open_http2(mut self) -> io::Result<H2Opening<'io, 'socket>> {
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
            Err(reason) => return self.reject_opening(reason),
        };
        Ok(H2Opening {
            traffic: self.write_application(&SETTINGS_ACK)?,
            connection: SendWindow::new(DEFAULT_SEND_WINDOW)
                .map_err(|_| io::ErrorKind::InvalidData)?,
            initial_window: settings
                .initial_window_size()
                .unwrap_or(DEFAULT_SEND_WINDOW),
            maximum_frame: settings
                .max_frame_size()
                .unwrap_or(INITIAL_MAX_FRAME as u32),
            awaiting_ack: true,
        })
    }

    pub(super) fn send_control(self, frame: ControlFrame) -> io::Result<Self> {
        let mut wire = [0; 17];
        let length = frame
            .encode(&mut wire)
            .map_err(|_| io::ErrorKind::InvalidData)?;
        self.write_application(&wire[..length])
    }

    pub(super) fn reject_opening<T>(self, reason: Reason) -> io::Result<T> {
        self.send_control(ControlFrame::GoAway {
            last_stream_id: 0,
            reason,
        })?
        .close()?;
        Err(io::ErrorKind::InvalidData.into())
    }
}

enum OpeningFrame {
    Ping([u8; 8]),
    Ignore,
    Settings(PeerSettings),
    Ack,
    Grant(std::num::NonZeroU32),
    StreamGrant(Option<std::num::NonZeroU32>),
    Next([u8; FRAME_HEADER_BYTES]),
}

#[derive(Clone, Copy)]
pub(super) enum Until {
    Frame,
    BufferedDrained,
    Credit,
}

impl H2Opening<'_, '_> {
    /// Inspect only the current authenticated plaintext. A partial frame
    /// must not make an otherwise writable response wait for another record.
    fn has_buffered_frame(&self) -> bool {
        let super::InputState::Buffered(wire, range) = &self.traffic.state else {
            return false;
        };
        let bytes = &wire[range.clone()];
        bytes.len() >= FRAME_HEADER_BYTES
            && bytes.len() - FRAME_HEADER_BYTES
                >= u32::from_be_bytes([0, bytes[0], bytes[1], bytes[2]]) as usize
    }

    /// Only connection controls preceding the first stream. Return all other
    /// headers verbatim to the stream parser, including extension frames.
    pub(crate) fn next_input(self) -> io::Result<(Self, [u8; FRAME_HEADER_BYTES])> {
        self.next_input_for(None)
    }

    pub(super) fn next_input_for(
        self,
        active: Option<(u32, &mut SendWindow)>,
    ) -> io::Result<(Self, [u8; FRAME_HEADER_BYTES])> {
        let (opening, header) = self.read_controls(active, Until::Frame)?;
        Ok((opening, header.ok_or(io::ErrorKind::InvalidData)?))
    }

    // dark: #8602. During response backpressure, return immediately on
    // usable credit, without blocking on a subsequent application frame.
    pub(super) fn read_controls(
        mut self,
        mut active: Option<(u32, &mut SendWindow)>,
        until: Until,
    ) -> io::Result<(Self, Option<[u8; FRAME_HEADER_BYTES]>)> {
        loop {
            self.traffic.input.remaining()?;
            let writable = match until {
                Until::Frame => false,
                Until::BufferedDrained => true,
                Until::Credit => {
                    self.connection.available() > 0
                        && active
                            .as_ref()
                            .is_some_and(|(_, window)| window.available() > 0)
                }
            };
            if writable && !self.has_buffered_frame() {
                return Ok((self, None));
            }
            match read_opening_frame(
                &mut self.traffic,
                self.awaiting_ack,
                active.as_ref().map(|(id, _)| *id),
            )? {
                Err(reason) => return self.traffic.reject_opening(reason),
                Ok(OpeningFrame::Next(header)) => return Ok((self, Some(header))),
                Ok(OpeningFrame::Ping(payload)) => {
                    self.traffic = self.traffic.send_control(ControlFrame::PingAck(payload))?;
                }
                Ok(OpeningFrame::Ignore) => {}
                Ok(OpeningFrame::Ack) => self.awaiting_ack = false,
                Ok(OpeningFrame::Settings(settings)) => {
                    if let Some((_, window)) = active.as_mut()
                        && let Some(new) = settings.initial_window_size()
                        && window
                            .adjust_stream_initial(self.initial_window, new)
                            .is_err()
                    {
                        return self.traffic.reject_opening(Reason::FLOW_CONTROL_ERROR);
                    }
                    self.initial_window = settings
                        .initial_window_size()
                        .unwrap_or(self.initial_window);
                    self.maximum_frame = settings.max_frame_size().unwrap_or(self.maximum_frame);
                    self.traffic = self.traffic.write_application(&SETTINGS_ACK)?;
                }
                Ok(OpeningFrame::StreamGrant(increment)) => {
                    let Some((stream_id, window)) = active.as_mut() else {
                        return Err(io::ErrorKind::InvalidData.into());
                    };
                    let reason = match increment {
                        None => Reason::PROTOCOL_ERROR,
                        Some(grant) if window.grant(grant).is_err() => Reason::FLOW_CONTROL_ERROR,
                        Some(_) => continue,
                    };
                    self.traffic
                        .send_control(ControlFrame::Reset {
                            stream_id: *stream_id,
                            reason,
                        })?
                        .close()?;
                    return Err(io::ErrorKind::InvalidData.into());
                }
                Ok(OpeningFrame::Grant(increment)) => {
                    if self.connection.grant(increment).is_err() {
                        return self.traffic.reject_opening(Reason::FLOW_CONTROL_ERROR);
                    }
                }
            }
        }
    }
}

fn read_opening_frame(
    input: &mut impl Read,
    awaiting_ack: bool,
    active: Option<u32>,
) -> io::Result<Result<OpeningFrame, Reason>> {
    let mut header = [0; FRAME_HEADER_BYTES];
    input.read_exact(&mut header)?;
    let length = u32::from_be_bytes([0, header[0], header[1], header[2]]) as usize;
    let stream = u32::from_be_bytes([header[5], header[6], header[7], header[8]]) & 0x7fff_ffff;
    let ack = header[4] & 1 != 0;
    Ok(match header[3] {
        _ if length > INITIAL_MAX_FRAME => Err(Reason::FRAME_SIZE_ERROR),
        8 if stream != 0 && Some(stream) != active => Err(Reason::PROTOCOL_ERROR),
        4 | 6 if stream != 0 => Err(Reason::PROTOCOL_ERROR),
        4 if ack && length != 0 => Err(Reason::FRAME_SIZE_ERROR),
        4 if ack && !awaiting_ack => Err(Reason::PROTOCOL_ERROR),
        4 if ack => Ok(OpeningFrame::Ack),
        4 => read_settings_body(input, length)?.map(OpeningFrame::Settings),
        6 if length != 8 => Err(Reason::FRAME_SIZE_ERROR),
        6 => {
            let mut payload = [0; 8];
            input.read_exact(&mut payload)?;
            Ok(if ack {
                OpeningFrame::Ignore
            } else {
                OpeningFrame::Ping(payload)
            })
        }
        8 => {
            let Ok(Some(window)) = WindowUpdateHeader::read(&header) else {
                return Ok(Err(Reason::FRAME_SIZE_ERROR));
            };
            let mut payload = [0; 4];
            input.read_exact(&mut payload)?;
            let increment = window.increment(&payload);
            if stream == 0 {
                increment
                    .map(OpeningFrame::Grant)
                    .map_err(|_| Reason::PROTOCOL_ERROR)
            } else {
                Ok(OpeningFrame::StreamGrant(increment.ok()))
            }
        }
        _ => Ok(OpeningFrame::Next(header)),
    })
}

fn read_initial_settings(input: &mut impl Read) -> io::Result<Result<PeerSettings, Reason>> {
    let mut header = [0; FRAME_HEADER_BYTES];
    input.read_exact(&mut header)?;
    let length = u32::from_be_bytes([0, header[0], header[1], header[2]]) as usize;
    let stream = u32::from_be_bytes([header[5], header[6], header[7], header[8]]) & 0x7fff_ffff;
    if header[3] != 4 || stream != 0 || header[4] & 1 != 0 {
        return Ok(Err(Reason::PROTOCOL_ERROR));
    }
    read_settings_body(input, length)
}

fn read_settings_body(
    input: &mut impl Read,
    length: usize,
) -> io::Result<Result<PeerSettings, Reason>> {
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

    #[test]
    fn opening_controls_check_lengths_stream_identity_credit_and_ack_epoch() {
        for (mut wire, reason) in [
            (&[0, 0, 7, 6, 0, 0, 0, 0, 0][..], Reason::FRAME_SIZE_ERROR),
            (&[0, 0, 8, 6, 0, 0, 0, 0, 1], Reason::PROTOCOL_ERROR),
            (&[0, 0, 1, 4, 1, 0, 0, 0, 0], Reason::FRAME_SIZE_ERROR),
            (&SETTINGS_ACK, Reason::PROTOCOL_ERROR),
            (&[0, 0, 4, 8, 0, 0, 0, 0, 1], Reason::PROTOCOL_ERROR),
            (&[0, 0, 3, 8, 0, 0, 0, 0, 0], Reason::FRAME_SIZE_ERROR),
            (
                &[0, 0, 4, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0],
                Reason::PROTOCOL_ERROR,
            ),
        ] {
            assert_eq!(
                read_opening_frame(&mut wire, false, None).unwrap().err(),
                Some(reason)
            );
        }
        let mut partial = &[0, 0, 8, 6, 0, 0, 0, 0, 0, 1, 2][..];
        assert!(
            matches!(read_opening_frame(&mut partial,true,None),Err(e) if e.kind()==io::ErrorKind::UnexpectedEof)
        );
    }
}
