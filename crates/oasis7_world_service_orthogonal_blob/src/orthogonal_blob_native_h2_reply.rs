//! Terminal storage response for one fully received request.
use super::super::super::h2_preface::Until;
use super::{CompletedBody, ControlFrame, DataFrameHeader, FirstHeaders, SendWindow, stream_id};
use crate::orthogonal_blob_read_http::BlobRoute;
use bounded_h2::unbuffered::encode_response_head;
use oasis7_client_api::{
    orthogonal_blob_upload::MAX_DATA_REPLY, orthogonal_response::MAX_RESPONSE_BYTES,
};
use std::{
    io::{self, Read, Write},
    num::NonZeroU32,
};

/// HPACK static status 200, then non-indexed literals using the static
/// content-type (31), content-length (28), allow-origin (20) and vary (59).
enum Response<'a> {
    Storage(Option<&'a str>),
    Control,
    Browser(&'static str),
}

// Literal fields without indexing. Every name and value is compiled in,
// independent of the request path and the contents of the page.
fn browser_headers(out: &mut [u8], mime: &str, length: usize) -> io::Result<usize> {
    let mut block = io::Cursor::new(out);
    block.write_all(b"\x88\x0f\x0d")?;
    block.write_all(&[length.ilog10() as u8 + 1])?;
    write!(block, "{length}")?;
    for &(name, value) in std::iter::once(&("content-type", mime)).chain(crate::browser::POLICY) {
        if name.len() >= 127 || value.len() >= 255 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        block.write_all(&[0, name.len() as u8])?;
        block.write_all(name.as_bytes())?;
        let len = value.len() as u8;
        if len >= 127 {
            block.write_all(&[127, len - 127])?;
        } else {
            block.write_all(&[len])?;
        }
        block.write_all(value.as_bytes())?;
    }
    Ok(block.position() as usize)
}

fn response_headers(out: &mut [u8], response: Response<'_>, length: usize) -> io::Result<usize> {
    let maximum = match response {
        Response::Storage(_) => MAX_DATA_REPLY,
        Response::Control => MAX_RESPONSE_BYTES,
        Response::Browser(_) => crate::browser::MAX_BYTES,
    };
    if !(1..=maximum).contains(&length) {
        return Err(io::ErrorKind::InvalidInput.into());
    }

    let origin = match response {
        Response::Storage(origin) => Some(origin),
        Response::Control => None,
        Response::Browser(mime) => return browser_headers(out, mime, length),
    };
    let mut block = io::Cursor::new(out);
    block.write_all(b"\x88\x0f\x10\x10application/json\x0f\x0d")?;
    block.write_all(&[length.ilog10() as u8 + 1])?;
    write!(&mut block, "{length}")?;
    if let Some(origin) = origin {
        cors(&mut block, origin)?;
    } else {
        block.write_all(NO_STORE)?;
    }
    Ok(block.position() as usize)
}

fn cors(block: &mut impl Write, origin: Option<&str>) -> io::Result<()> {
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
    Ok(())
}

/// Both literal names and the static policy values use a single HPACK
/// length octet. Never add them to the connection's dynamic table.
fn preflight_headers(out: &mut [u8], origin: Option<&str>, route: BlobRoute) -> io::Result<usize> {
    let (method, allowed) = match route {
        BlobRoute::Read(_) => (
            "GET",
            "X-Oasis7-Signed-Request, X-Oasis7-Session-Certificate",
        ),
        BlobRoute::Presign => ("POST", "Content-Type, X-Oasis7-Session-Certificate"),
        BlobRoute::Upload => (
            "POST",
            "Content-Type, X-Oasis7-Signed-Request, X-Oasis7-Session-Certificate, X-Oasis7-Upload-Token",
        ),
        BlobRoute::Browser(_)
        | BlobRoute::Other
        | BlobRoute::Resume
        | BlobRoute::Intent
        | BlobRoute::Register
        | BlobRoute::Revoke
        | BlobRoute::Authority
        | BlobRoute::View => {
            return Err(io::ErrorKind::InvalidInput.into());
        }
    };
    let mut block = io::Cursor::new(out);
    block.write_all(&[0x89])?; // static :status 204, no Content-Length or DATA
    cors(&mut block, origin)?;
    for (name, value) in [
        ("access-control-allow-methods", method),
        ("access-control-allow-headers", allowed),
    ] {
        if name.len() >= 127 || value.len() >= 127 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        block.write_all(&[0, name.len() as u8])?;
        block.write_all(name.as_bytes())?;
        block.write_all(&[value.len() as u8])?;
        block.write_all(value.as_bytes())?;
    }
    Ok(block.position() as usize)
}

// Non-indexed literal using static cache-control (24).
const NO_STORE: &[u8] = b"\x0f\x09\x08no-store";

impl FirstHeaders<'_, '_> {
    /// Reject without buffering or draining untrusted request DATA. End the
    /// only stream and retire the connection, even for early length errors.
    pub(crate) fn reject_control(self, status: u16) -> io::Result<()> {
        let status = if (400..600).contains(&status) {
            status
        } else {
            503
        };
        let mut block = [0; 32];
        let mut out = io::Cursor::new(&mut block[..]);
        // Indexed name :status (8), three decimal bytes.
        write!(out, "\x08\x03{status}")?;
        out.write_all(NO_STORE)?;
        if status == 429 {
            // Indexed name retry-after (53).
            out.write_all(b"\x0f\x26\x011")?;
        }
        let length = out.position() as usize;
        let stream = NonZeroU32::new(self.stream).ok_or(io::ErrorKind::InvalidData)?;
        let header =
            encode_response_head(stream, length, true).map_err(|_| io::ErrorKind::InvalidData)?;
        self.opening
            .traffic
            .write_application(&header)?
            .write_application(&block[..length])?
            .send_control(ControlFrame::GoAway {
                last_stream_id: stream.get(),
                reason: bounded_h2::Reason::NO_ERROR,
            })?
            .close()
    }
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

    pub(crate) fn finish_preflight(
        mut self,
        origin: Option<&str>,
        route: BlobRoute,
    ) -> io::Result<()> {
        let invalid = io::ErrorKind::InvalidData;
        let stream = NonZeroU32::new(self.headers.stream).ok_or(invalid)?;
        self = self.poll_reply(Until::BufferedDrained)?;
        let mut block = [0; 704];
        let length = preflight_headers(&mut block, origin, route)?;
        let header = encode_response_head(stream, length, true).map_err(|_| invalid)?;
        self.headers
            .opening
            .traffic
            .write_application(&header)?
            .write_application(&block[..length])?
            .send_control(ControlFrame::GoAway {
                last_stream_id: stream.get(),
                reason: bounded_h2::Reason::NO_ERROR,
            })?
            .close()
    }

    /// The caller supplies the already signed bytes and matched origin.
    /// The single-stream carrier sends no further responses on this socket.
    // dark: #8602
    pub(crate) fn finish_json(self, origin: Option<&str>, body: &[u8]) -> io::Result<()> {
        self.finish_response(Response::Storage(origin), body)
    }

    pub(crate) fn finish_control(self, body: &[u8]) -> io::Result<()> {
        self.finish_response(Response::Control, body)
    }

    pub(crate) fn finish_browser(self, asset: crate::browser::Asset<'_>) -> io::Result<()> {
        self.finish_response(Response::Browser(asset.mime), asset.body)
    }

    fn finish_response(mut self, response: Response<'_>, mut body: &[u8]) -> io::Result<()> {
        let invalid = io::ErrorKind::InvalidData;
        let stream = NonZeroU32::new(self.headers.stream).ok_or(invalid)?;
        self = self.poll_reply(Until::BufferedDrained)?;
        let mut block = [0; 576];
        let length = response_headers(&mut block, response, body.len())?;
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
                .min(super::FRAME_LIMIT)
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
        let used = response_headers(
            &mut buffer,
            Response::Storage(Some(&"a".repeat(n))),
            MAX_DATA_REPLY,
        )
        .unwrap();
        let start = used - 9 - n - bytes.len();
        assert_eq!(&buffer[start..start + bytes.len()], bytes);
    }
    assert!(response_headers(&mut buffer, Response::Storage(None), MAX_DATA_REPLY + 1).is_err());
    assert!(response_headers(&mut buffer, Response::Storage(Some("bad\r\n")), 1).is_err());
    assert!(response_headers(&mut buffer, Response::Storage(Some(&"a".repeat(513))), 1).is_err());
}

#[path = "orthogonal_blob_native_h2_download.rs"]
mod download;
