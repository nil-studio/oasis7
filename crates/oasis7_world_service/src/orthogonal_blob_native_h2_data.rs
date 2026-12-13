//! One selected stream. Only a fully consumed body can hand off a reply.
use super::{FRAME_LIMIT, FirstHeaders, Header, discard_frame, stream_id};
use bounded_h2::unbuffered::{ControlFrame, DataFrameHeader, SendWindow};
use std::io::{self, Read};

pub(crate) struct CompletedBody<'io, 'socket> {
    pub(crate) headers: FirstHeaders<'io, 'socket>,
    pub(crate) send: SendWindow,
}

impl<'io, 'socket> FirstHeaders<'io, 'socket> {
    /// Provisional bytes only. Publish at the caller after successful return.
    /// Framing, sink or transport failures drop the connection and its table.
    // dark: #8602
    pub(crate) fn receive_body(
        mut self,
        length: u64,
        mut sink: impl FnMut(&[u8]) -> io::Result<()>,
    ) -> io::Result<CompletedBody<'io, 'socket>> {
        let invalid = io::ErrorKind::InvalidData;
        let mut send = SendWindow::new(self.opening.initial_window).map_err(|_| invalid)?;
        let mut remaining = length;
        while !self.end_stream {
            let header;
            (self.opening, header) = self
                .opening
                .next_input_for(Some((self.stream, &mut send)))?;
            let size = u32::from_be_bytes([0, header[0], header[1], header[2]]);
            match header[3] {
                10..=255 => discard_frame(&mut self.opening.traffic, size as usize)?,
                2 if size == 5 && stream_id(header) != 0 => {
                    let mut priority = [0; 5];
                    self.opening.traffic.read_exact(&mut priority)?;
                    let parent =
                        u32::from_be_bytes(priority[..4].try_into().unwrap()) & 0x7fff_ffff;
                    if parent == stream_id(header) {
                        self.opening.traffic =
                            self.opening.traffic.send_control(ControlFrame::Reset {
                                stream_id: parent,
                                reason: bounded_h2::Reason::PROTOCOL_ERROR,
                            })?;
                        if parent == self.stream {
                            self.opening.traffic.close()?;
                            return Err(invalid.into());
                        }
                    }
                }
                0 if stream_id(header) == self.stream => {
                    self.end_stream =
                        consume_data(&mut self.opening.traffic, header, &mut remaining, &mut sink)?;
                    // The complete frame, including padding, was consumed. A
                    // final stream needs no further stream-level input credit.
                    if size != 0 {
                        self.opening.traffic =
                            self.opening
                                .traffic
                                .send_control(ControlFrame::WindowUpdate {
                                    stream_id: 0,
                                    increment: size,
                                })?;
                        if !self.end_stream {
                            self.opening.traffic =
                                self.opening
                                    .traffic
                                    .send_control(ControlFrame::WindowUpdate {
                                        stream_id: self.stream,
                                        increment: size,
                                    })?;
                        }
                    }
                }
                _ => return Err(invalid.into()),
            }
        }
        if remaining != 0 {
            return Err(invalid.into());
        }
        Ok(CompletedBody {
            headers: self,
            send,
        })
    }
}

fn consume_data(
    input: &mut impl Read,
    header: Header,
    remaining: &mut u64,
    sink: &mut impl FnMut(&[u8]) -> io::Result<()>,
) -> io::Result<bool> {
    let invalid = io::ErrorKind::InvalidData;
    let data = DataFrameHeader::read(&header, FRAME_LIMIT)
        .map_err(|_| invalid)?
        .ok_or(invalid)?;
    let padding = if data.is_padded() {
        if data.flow_controlled_len() == 0 {
            return Err(invalid.into());
        }
        let mut byte = [0];
        input.read_exact(&mut byte)?;
        Some(byte[0])
    } else {
        None
    };
    let body = data.body_range(padding).map_err(|_| invalid)?;
    let mut left = body.len();
    let next = remaining.checked_sub(left as u64).ok_or(invalid)?;
    if data.is_end_stream() && next != 0 {
        return Err(invalid.into());
    }
    let mut scratch = [0; 256];
    while left > 0 {
        let n = left.min(scratch.len());
        input.read_exact(&mut scratch[..n])?;
        sink(&scratch[..n])?;
        left -= n;
    }
    discard_frame(input, data.flow_controlled_len() - body.end)?;
    *remaining = next;
    Ok(data.is_end_stream())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_or_incomplete_data_never_completes_or_consumes_length() {
        for (flags, mut bytes, length) in [
            (9, &[][..], 0),
            (9, &[2, 1], 0),
            (1, &[1], 2),
            (0, &[1, 2], 1),
        ] {
            let mut remaining = length;
            let header = [0, 0, bytes.len() as u8, 0, flags, 0, 0, 0, 1];
            assert!(
                consume_data(&mut bytes, header, &mut remaining, &mut |_| panic!(
                    "invalid fragment"
                ))
                .is_err()
            );
            assert_eq!(remaining, length);
        }
        let mut remaining = 512;
        let mut calls = 0;
        let header = [0, 2, 0, 0, 1, 0, 0, 0, 1];
        let error = consume_data(&mut &[0; 512][..], header, &mut remaining, &mut |bytes| {
            calls += 1;
            assert_eq!(bytes.len(), 256);
            Err(io::ErrorKind::WriteZero.into())
        })
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::WriteZero);
        assert_eq!((remaining, calls), (512, 1));
        assert!(consume_data(&mut &[0; 257][..], header, &mut remaining, &mut |_| Ok(())).is_err());
        assert_eq!(remaining, 512);
    }
}
