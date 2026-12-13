//! One selected stream. Only a fully consumed body can hand off a reply.
use super::{
    FRAME_LIMIT, Field, FirstHeaders, Header, NativeFieldBlock, PaidHeaderSyntax, discard_frame,
    read_block, stream_id,
};
use bounded_h2::unbuffered::{ControlFrame, DataFrameHeader, SendWindow};
use std::io::{self, Read};

pub(crate) struct CompletedBody<'io, 'socket> {
    pub(crate) headers: FirstHeaders<'io, 'socket>,
    pub(crate) send: SendWindow,
}

impl<'io, 'socket> FirstHeaders<'io, 'socket> {
    fn skip_auxiliary(mut self, header: Header) -> io::Result<Self> {
        let size = u32::from_be_bytes([0, header[0], header[1], header[2]]);
        match header[3] {
            10..=255 => discard_frame(&mut self.opening.traffic, size as usize)?,
            2 if size == 5 && stream_id(header) != 0 => {
                let mut priority = [0; 5];
                self.opening.traffic.read_exact(&mut priority)?;
                let parent = u32::from_be_bytes(priority[..4].try_into().unwrap()) & 0x7fff_ffff;
                if parent == stream_id(header) {
                    self.opening.traffic =
                        self.opening.traffic.send_control(ControlFrame::Reset {
                            stream_id: parent,
                            reason: bounded_h2::Reason::PROTOCOL_ERROR,
                        })?;
                    if parent == self.stream {
                        self.opening.traffic.close()?;
                        return Err(io::ErrorKind::InvalidData.into());
                    }
                }
            }
            _ => return Err(io::ErrorKind::InvalidData.into()),
        }
        Ok(self)
    }

    /// Provisional bytes only. Publish at the caller after successful return.
    /// Framing, sink or transport failures drop the connection and its table.
    // dark: #8602
    pub(crate) fn receive_body(
        mut self,
        syntax: &PaidHeaderSyntax,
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
                2 | 10..=255 => self = self.skip_auxiliary(header)?,
                1 if stream_id(header) == self.stream => {
                    // Decode on the original dynamic table, even for an
                    // empty block. No trailer changes the admitted request.
                    let block = NativeFieldBlock::new(&mut self.table, syntax.syntax())?;
                    let mut fields = Trailers::default();
                    let delivered =
                        read_block(&mut self.opening.traffic, header, block, |field| {
                            fields.observe(field);
                            Ok(())
                        })?;
                    if !delivered || fields.invalid || remaining != 0 || header[4] & 1 == 0 {
                        self.opening
                            .traffic
                            .send_control(ControlFrame::Reset {
                                stream_id: self.stream,
                                reason: bounded_h2::Reason::PROTOCOL_ERROR,
                            })?
                            .close()?;
                        return Err(invalid.into());
                    }
                    self.end_stream = true;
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

// HPACK validates octets and list size. Keep only enough of the name
// to reject pseudo-headers, connection fields and late framing/authority.
#[derive(Default)]
struct Trailers {
    name: [u8; 32],
    len: usize,
    value_seen: bool,
    trailing_space: bool,
    invalid: bool,
}

impl Trailers {
    fn observe(&mut self, field: Field<'_>) {
        match field {
            Field::Begin(_) => {
                self.len = 0;
                self.value_seen = false;
                self.trailing_space = false;
            }
            Field::Name(bytes) => {
                self.invalid |= bytes.contains(&b':') || bytes.iter().any(u8::is_ascii_uppercase);
                if let Some(dst) = self.name.get_mut(self.len..) {
                    let n = dst.len().min(bytes.len());
                    dst[..n].copy_from_slice(&bytes[..n]);
                }
                self.len += bytes.len();
            }
            Field::Value(bytes) => {
                if let Some(first) = bytes.first() {
                    self.invalid |= !self.value_seen && matches!(first, b' ' | b'\t');
                    self.trailing_space = matches!(bytes.last(), Some(b' ' | b'\t'));
                    self.value_seen = true;
                }
            }
            Field::End => {
                self.invalid |= self.trailing_space
                    || matches!(
                        self.name.get(..self.len),
                        Some(
                            b"" | b"host"
                                | b"connection"
                                | b"keep-alive"
                                | b"proxy-connection"
                                | b"transfer-encoding"
                                | b"content-length"
                                | b"upgrade"
                                | b"te"
                                | b"trailer"
                                | b"authorization"
                                | b"origin"
                                | b"content-type"
                                | b"content-encoding"
                                | b"access-control-request-method"
                                | b"access-control-request-headers"
                                | b"x-oasis7-upload-token"
                                | b"x-oasis7-signed-request"
                                | b"x-oasis7-session-certificate"
                        )
                    );
            }
        }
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
    fn trailers_cannot_supply_late_upload_or_representation_fields() {
        for name in [
            "x-oasis7-upload-token",
            "content-type",
            "content-encoding",
            "x-oasis7-signed-request",
            "x-oasis7-session-certificate",
            "access-control-request-method",
            "access-control-request-headers",
        ] {
            let mut fields = Trailers::default();
            for byte in name.as_bytes().chunks(1) {
                fields.observe(Field::Name(byte));
            }
            fields.observe(Field::Value(b"late"));
            fields.observe(Field::End);
            assert!(fields.invalid, "{name}");
        }
    }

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

// dark: #8602
#[path = "orthogonal_blob_native_h2_reply.rs"]
mod reply;
