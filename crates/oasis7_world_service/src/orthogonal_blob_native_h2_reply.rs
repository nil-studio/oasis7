//! Terminal storage response for one fully received request.
use super::super::super::h2_preface::Until;
use super::{CompletedBody, ControlFrame, DataFrameHeader, SendWindow, stream_id};
use bounded_h2::unbuffered::encode_response_head;
use oasis7_client_api::orthogonal_blob_upload::MAX_DATA_REPLY;
use std::{
    io::{self, Read, Write},
    num::NonZeroU32,
};

/// HPACK static status 200, then non-indexed literals using the static
/// content-type (31), content-length (28), allow-origin (20) and vary (59).
fn json_headers(out: &mut [u8], origin: Option<&str>, length: usize) -> io::Result<usize> {
    if !(1..=MAX_DATA_REPLY).contains(&length) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut block = io::Cursor::new(out);
    block.write_all(b"\x88\x0f\x10\x10application/json\x0f\x0d")?;
    block.write_all(&[length.ilog10() as u8 + 1])?;
    write!(&mut block, "{length}")?;
    if let Some(origin) = origin {
        if origin.is_empty()
            || origin.len() > 512
            || !origin.bytes().all(|b| (33..=126).contains(&b))
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        block.write_all(&[15, 5])?;
        let mut n = origin.len();
        if n >= 127 {
            block.write_all(&[127])?;
            n -= 127;
            while n >= 128 {
                block.write_all(&[((n & 127) as u8) | 128])?;
                n >>= 7;
            }
        }
        block.write_all(&[n as u8])?;
        block.write_all(origin.as_bytes())?;
        block.write_all(b"\x0f\x2c\x06Origin")?;
    }
    Ok(block.position() as usize)
}

impl CompletedBody<'_, '_> {
    fn poll_reply(mut self, until: Until) -> io::Result<Self> {
        loop {
            let next;
            (self.headers.opening, next) = self
                .headers
                .opening
                .read_controls(Some((self.headers.stream, &mut self.send)), until)?;
            if let Some(frame) = next {
                if frame[3] == 3
                    && stream_id(frame) == self.headers.stream
                    && frame[..3] == [0, 0, 4]
                {
                    self.headers.opening.traffic.read_exact(&mut [0; 4])?;
                    self.headers.opening.traffic.close()?;
                    return Err(io::ErrorKind::ConnectionReset.into());
                }
                if frame[3] == 7 && stream_id(frame) == 0 {
                    let n = u32::from_be_bytes([0, frame[0], frame[1], frame[2]]) as usize;
                    if n < 8 {
                        return Err(io::ErrorKind::InvalidData.into());
                    }
                    let mut fixed = [0; 8];
                    self.headers.opening.traffic.read_exact(&mut fixed)?;
                    super::discard_frame(&mut self.headers.opening.traffic, n - 8)?;
                    // A graceful peer GOAWAY rules out new server streams,
                    // not a response on this already accepted client stream.
                    if fixed[4..] != [0; 4] {
                        return Err(io::ErrorKind::ConnectionAborted.into());
                    }
                } else {
                    self.headers = self.headers.skip_auxiliary(frame)?;
                }
                continue;
            }
            return Ok(self);
        }
    }

    /// The caller supplies the already signed bytes and matched origin.
    /// The single-stream carrier sends no further responses on this socket.
    // dark: #8602
    pub(crate) fn finish_json(mut self, origin: Option<&str>, mut body: &[u8]) -> io::Result<()> {
        let invalid = io::ErrorKind::InvalidData;
        let stream = NonZeroU32::new(self.headers.stream).ok_or(invalid)?;
        self = self.poll_reply(Until::BufferedDrained)?;
        let mut block = [0; 576];
        let length = json_headers(&mut block, origin, body.len())?;
        let header = encode_response_head(stream, length, false).map_err(|_| invalid)?;
        self.headers.opening.traffic = self
            .headers
            .opening
            .traffic
            .write_application(&header)?
            .write_application(&block[..length])?;
        while !body.is_empty() {
            self = self.poll_reply(Until::Credit)?;
            let opening = &mut self.headers.opening.connection;
            let len = body
                .len()
                .min(opening.available().min(self.send.available()) as usize);
            let header = DataFrameHeader::encode_unpadded(stream, len, len == body.len())
                .map_err(|_| invalid)?;
            let debit =
                SendWindow::stage_data(opening, &mut self.send, len).map_err(|_| invalid)?;
            self.headers.opening.traffic = self
                .headers
                .opening
                .traffic
                .write_application(&header)?
                .write_application(&body[..len])?;
            debit.commit();
            body = &body[len..];
        }
        self.headers
            .opening
            .traffic
            .send_control(ControlFrame::GoAway {
                last_stream_id: stream.get(),
                reason: bounded_h2::Reason::NO_ERROR,
            })?
            .close()
    }
}

#[test]
fn bounded_json_headers_use_hpack_lengths_and_refuse_invalid_metadata() {
    let mut buffer = [0; 576];
    for (n, bytes) in [
        (126, &[126][..]),
        (127, &[127, 0]),
        (255, &[127, 128, 1]),
        (512, &[127, 129, 3]),
    ] {
        let used = json_headers(&mut buffer, Some(&"a".repeat(n)), MAX_DATA_REPLY).unwrap();
        let start = used - 9 - n - bytes.len();
        assert_eq!(&buffer[start..start + bytes.len()], bytes);
    }
    assert!(json_headers(&mut buffer, None, MAX_DATA_REPLY + 1).is_err());
    assert!(json_headers(&mut buffer, Some("bad\r\n"), 1).is_err());
    assert!(json_headers(&mut buffer, Some(&"a".repeat(513)), 1).is_err());
}
