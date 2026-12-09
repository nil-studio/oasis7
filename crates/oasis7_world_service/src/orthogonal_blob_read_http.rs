//! Authenticated CAS GET transport; stream metadata is provisional until EOF.
use crate::orthogonal_blob::{BlobError, BlobProvider, CurrentWorld, ReadTransportSink};
use oasis7_cas::verified_retention::{OrdinaryPhase, RetentionError};
use oasis7_client_api::{
    orthogonal_blob_read::ExpectedReadMetadata,
    orthogonal_control::{BlobReadRequest, blob_read_path},
};
use oasis7_proto::{memory_budget::MemoryReservation, orthogonal_intent::SessionDelegationCert};
use serde::Deserialize;
use std::{
    collections::HashMap,
    io::{self, Read, Write},
    net::{Shutdown, TcpStream},
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant},
};

#[path = "orthogonal_blob_header_framing.rs"]
mod header_framing;
use header_framing::{HEADER_LIMIT, HeaderFraming, HeaderProgress};
const HEADER_CHARGE: usize = 24 * 1024;
/// Same-parent startup admission for configuration and eight complete header/wait slots.
pub const HTTP_ADMISSION_BYTES: usize = 8192 + 8 * HEADER_CHARGE + 16 * 4096;
pub(crate) type Result<T> = std::result::Result<T, u16>;
pub(crate) fn storage(error: BlobError) -> u16 {
    match error {
        BlobError::Authority(_) => 403,
        BlobError::Retention(RetentionError::Backpressure) => 429,
        BlobError::Retention(RetentionError::MissingBlob) => 422,
        _ => 503,
    }
}
pub(crate) struct Timed<'a> {
    pub(crate) socket: &'a mut TcpStream,
    pub(crate) deadline: Instant,
}
impl Timed<'_> {
    pub(crate) fn remaining(&self) -> io::Result<Duration> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(left)
    }
}
impl Read for Timed<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.socket.set_read_timeout(Some(self.remaining()?))?;
        self.socket.read(bytes)
    }
}
impl Write for Timed<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.socket.set_write_timeout(Some(self.remaining()?))?;
        self.socket.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.socket.flush()
    }
}
pub(crate) struct Admission<'a> {
    count: &'a AtomicUsize,
}
impl Drop for Admission<'_> {
    fn drop(&mut self) {
        self.count.fetch_sub(1, Ordering::AcqRel);
    }
}
pub(crate) struct Request {
    pub(crate) path: String,
    pub(crate) raw: Vec<u8>,
    pub(crate) certificate: Vec<u8>,
    pub(crate) options: bool,
}
pub(crate) fn lower_hex(value: &str, limit: usize) -> Result<Vec<u8>> {
    if value.len() > limit * 2 {
        return Err(413);
    }
    if !value.len().is_multiple_of(2)
        || !value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(400);
    }
    hex::decode(value).map_err(|_| 400_u16)
}
pub(crate) fn read_head(input: &mut impl Read) -> Result<Vec<u8>> {
    let mut bytes = Vec::with_capacity(HEADER_LIMIT);
    let mut framing = HeaderFraming::new();
    loop {
        // The plaintext transport has no pushback. A record carrier can feed
        // an entire authenticated slice and keep its unconsumed body.
        let mut byte = [0];
        input.read_exact(&mut byte).map_err(|e| {
            if matches!(
                e.kind(),
                io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
            ) {
                408_u16
            } else {
                400_u16
            }
        })?;
        bytes.push(byte[0]);
        match framing.feed(&byte).1 {
            HeaderProgress::Incomplete => {}
            HeaderProgress::Complete => return Ok(bytes),
            HeaderProgress::InvalidUtf8 => return Err(400),
            HeaderProgress::TooLarge => return Err(413),
        }
    }
}
pub(crate) struct Head<'a> {
    pub(crate) method: &'a str,
    pub(crate) path: &'a str,
    pub(crate) fields: HashMap<&'static str, &'a str>,
}
pub(crate) fn parse_head<'a>(
    bytes: &'a [u8],
    origins: &[String],
    cors: &mut String,
    data: bool,
) -> Result<Head<'a>> {
    let text = std::str::from_utf8(bytes.strip_suffix(b"\r\n\r\n").ok_or(400_u16)?)
        .map_err(|_| 400_u16)?;
    let mut origin = None;
    for line in text.split("\r\n").skip(1) {
        if let Some((name, value)) = line.split_once(':')
            && name.trim().eq_ignore_ascii_case("origin")
        {
            if name != name.trim() || origin.is_some() {
                return Err(400);
            }
            let value = value.strip_prefix(' ').unwrap_or(value);
            if !origins.iter().any(|allowed| allowed == value) {
                return Err(403);
            }
            origin = Some(value);
        }
    }
    if let Some(origin) = origin {
        *cors = format!("Access-Control-Allow-Origin: {origin}\r\nVary: Origin\r\n");
    }
    let mut lines = text.split("\r\n");
    let mut first = lines.next().ok_or(400_u16)?.split(' ');
    let method = first.next().ok_or(400_u16)?;
    let path = first.next().ok_or(400_u16)?;
    if first.next() != Some("HTTP/1.1") || first.next().is_some() {
        return Err(400);
    }
    // Preserve the legacy GET entry's path/method rejection precedence.
    if !data {
        let cid = path.strip_prefix("/v1/blobs/").ok_or(404_u16)?;
        if cid.len() != 64 || lower_hex(cid, 32).is_err() {
            return Err(404);
        }
        if method != "GET" && method != "OPTIONS" {
            return Err(405);
        }
    }
    let known = [
        "host",
        "content-length",
        "transfer-encoding",
        "content-encoding",
        "origin",
        "x-oasis7-signed-request",
        "x-oasis7-session-certificate",
        "x-oasis7-upload-token",
        "access-control-request-method",
        "access-control-request-headers",
        "content-type",
    ];
    let mut fields = HashMap::new();
    for line in lines {
        let (name, value) = line.split_once(':').ok_or(400_u16)?;
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
            || !value.bytes().all(|b| (32..=126).contains(&b))
        {
            return Err(400);
        }
        if let Some(name) = known.iter().find(|known| name.eq_ignore_ascii_case(known))
            && (data || *name != "content-type")
            && fields
                .insert(*name, value.strip_prefix(' ').unwrap_or(value))
                .is_some()
        {
            return Err(400);
        }
    }
    if fields.get("host").is_none_or(|v| v.is_empty())
        || fields.contains_key("transfer-encoding")
        || fields
            .get("content-encoding")
            .is_some_and(|v| *v != "identity")
    {
        return Err(400);
    }
    Ok(Head {
        method,
        path,
        fields,
    })
}
pub(crate) fn get_request(head: Head<'_>) -> Result<Request> {
    let Head {
        method,
        path,
        fields,
    } = head;
    let cid = path.strip_prefix("/v1/blobs/").ok_or(404_u16)?;
    if cid.len() != 64 || lower_hex(cid, 32).is_err() {
        return Err(404);
    }
    let options = method == "OPTIONS";
    if method != "GET" && !options {
        return Err(405);
    }
    if fields.contains_key("x-oasis7-upload-token")
        || fields.get("content-length").is_some_and(|v| *v != "0")
    {
        return Err(400);
    }
    if options {
        if fields.get("access-control-request-method") != Some(&"GET") {
            return Err(400);
        }
        if let Some(headers) = fields.get("access-control-request-headers") {
            for field in headers.split(',').map(str::trim) {
                if !["x-oasis7-signed-request", "x-oasis7-session-certificate"]
                    .iter()
                    .any(|known| field.eq_ignore_ascii_case(known))
                {
                    return Err(400);
                }
            }
        }
    }
    let raw = fields
        .get("x-oasis7-signed-request")
        .map(|v| lower_hex(v, 4096))
        .transpose()?
        .unwrap_or_default();
    let certificate = fields
        .get("x-oasis7-session-certificate")
        .map(|v| lower_hex(v, 256))
        .transpose()?
        .unwrap_or_default();
    if !options && (raw.is_empty() || SessionDelegationCert::decode(&certificate).is_err()) {
        return Err(400);
    }
    Ok(Request {
        path: path.into(),
        raw,
        certificate,
        options,
    })
}
fn request(input: &mut Timed<'_>, origins: &[String], cors: &mut String) -> Result<Request> {
    get_request(parse_head(&read_head(input)?, origins, cors, false)?)
}
pub(crate) fn no_extra(input: &mut Timed<'_>) -> Result<()> {
    input.socket.set_nonblocking(true).map_err(|_| 503_u16)?;
    let extra = input.socket.peek(&mut [0]);
    input.socket.set_nonblocking(false).map_err(|_| 503_u16)?;
    match extra {
        Ok(n) if n > 0 => Err(400),
        Err(error) if error.kind() != io::ErrorKind::WouldBlock => Err(400),
        _ => Ok(()),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClosedRead {
    request: BlobReadRequest,
    subject_public_key: String,
    signature_hex: String,
}
fn trusted_origin(value: &str) -> bool {
    if value.len() > 512 || !value.bytes().all(|b| (33..=126).contains(&b)) {
        return false;
    }
    let Some((scheme, authority)) = value.split_once("://") else {
        return false;
    };
    if authority.is_empty() || authority.contains(['/', '?', '#', '@']) {
        return false;
    }
    scheme == "https"
        || (scheme == "http"
            && authority
                .parse::<std::net::SocketAddr>()
                .or_else(|_| format!("{authority}:80").parse())
                .is_ok_and(|a| a.ip().is_loopback()))
}

pub struct BlobReadHttp<'a, C> {
    pub(crate) provider: &'a BlobProvider,
    pub(crate) current: &'a C,
    pub(crate) signer: &'a ed25519_dalek::SigningKey,
    pub(crate) key: String,
    pub(crate) origins: Vec<String>,
    pub(crate) timeout: Duration,
    headers: AtomicUsize,
    _memory: MemoryReservation,
}
impl<'a, C: CurrentWorld> BlobReadHttp<'a, C> {
    pub fn new(
        provider: &'a BlobProvider,
        current: &'a C,
        signer: &'a ed25519_dalek::SigningKey,
        key: String,
        origins: Vec<String>,
        timeout: Duration,
    ) -> std::result::Result<Self, String> {
        let memory = provider
            .reserve_transport(HTTP_ADMISSION_BYTES)
            .map_err(|_| "HTTP admission budget")?;
        let configuration = origins.iter().fold(
            key.capacity()
                .saturating_add(
                    origins
                        .capacity()
                        .saturating_mul(std::mem::size_of::<String>()),
                )
                .saturating_add(std::mem::size_of::<Self>()),
            |n, s| n.saturating_add(s.capacity()),
        );
        if key != hex::encode(signer.verifying_key().to_bytes())
            || configuration > 8192
            || origins.len() > 8
            || timeout.is_zero()
            || timeout > Duration::from_secs(120)
            || origins.iter().any(|v| !trusted_origin(v))
        {
            return Err("invalid download HTTP configuration".into());
        }
        Ok(Self {
            provider,
            current,
            signer,
            key,
            origins,
            timeout,
            headers: AtomicUsize::new(0),
            _memory: memory,
        })
    }
    #[cfg(test)]
    pub(crate) fn active_headers(&self) -> usize {
        self.headers.load(Ordering::Acquire)
    }
    pub(crate) fn admit(&self) -> Result<Admission<'_>> {
        self.headers
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < 8).then_some(n + 1)
            })
            .map_err(|_| 429_u16)?;
        Ok(Admission {
            count: &self.headers,
        })
    }
    pub fn serve_connection(&self, socket: &mut TcpStream) -> io::Result<()> {
        let result = (|| {
            socket.set_nonblocking(false)?;
            let mut timed = Timed {
                socket,
                deadline: Instant::now() + self.timeout,
            };
            let mut started = false;
            let mut cors = String::new();
            let result = self.serve(&mut timed, &mut started, &mut cors);
            if let Err(status) = result
                && !started
            {
                write!(
                    timed,
                    "HTTP/1.1 {status} Rejected\r\n{cors}Content-Length: 0\r\nConnection: close\r\n{}\r\n",
                    if status == 429 {
                        "Retry-After: 1\r\n"
                    } else {
                        ""
                    }
                )?;
            }
            Ok(())
        })();
        let closed = socket.shutdown(Shutdown::Both);
        result.and(closed)
    }

    fn serve(&self, output: &mut Timed<'_>, started: &mut bool, cors: &mut String) -> Result<()> {
        let admission = self.admit()?;
        let request = request(output, &self.origins, cors)?;
        self.serve_read(output, started, cors, request, admission)
    }
    pub(crate) fn serve_read(
        &self,
        output: &mut Timed<'_>,
        started: &mut bool,
        cors: &mut String,
        request: Request,
        admission: Admission<'_>,
    ) -> Result<()> {
        no_extra(output)?;
        if request.options {
            *started = true;
            write!(output, "HTTP/1.1 204 No Content\r\n{cors}Access-Control-Allow-Methods: GET\r\nAccess-Control-Allow-Headers: X-Oasis7-Signed-Request, X-Oasis7-Session-Certificate\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").map_err(|_| 408_u16)?;
            return Ok(());
        }
        // Validate the closed fixed-size shape before the existing authority's
        // generic JSON pass, avoiding a large attacker-selected Value tree.
        let shape: ClosedRead = serde_json::from_slice(&request.raw).map_err(|_| 400_u16)?;
        if shape.subject_public_key.len() != 64
            || shape.signature_hex.len() != 128
            || shape.request.byte_len == 0
            || request.path != blob_read_path(&shape.request.cid)
        {
            return Err(400);
        }
        drop(shape);
        let (token, world, tick) = self
            .current
            .with_current(|a| {
                Ok((
                    a.authorize_blob_read(&request.raw, &request.certificate)
                        .map_err(BlobError::Authority)?,
                    a.identity().clone(),
                    a.tick(),
                ))
            })
            .map_err(storage)?;
        let expected = ExpectedReadMetadata::new(
            &world,
            &self.key,
            &request.raw,
            token.request().cid,
            token.request().byte_len,
        )
        .map_err(|_| 503_u16)?;
        let secret = zeroize::Zeroizing::new(hex::encode(self.signer.to_bytes()));
        let metadata = expected.sign(tick, &secret).map_err(|_| 503_u16)?;
        drop(secret);
        let metadata = Some(hex::encode(metadata));
        drop(expected);
        drop(request);
        let mut sink = HttpReadSink {
            output,
            started,
            cors,
            metadata,
            admission: Some(admission),
        };
        self.provider
            .read_transport_sink(self.current, &token, &mut sink)
            .map_err(storage)?;
        Ok(())
    }
}

struct HttpReadSink<'output, 'socket, 'headers> {
    output: &'output mut Timed<'socket>,
    started: &'output mut bool,
    cors: &'output mut String,
    metadata: Option<String>,
    admission: Option<Admission<'headers>>,
}

impl ReadTransportSink for HttpReadSink<'_, '_, '_> {
    fn begin_phase(&mut self, _: &mut OrdinaryPhase) -> io::Result<()> {
        Ok(())
    }

    fn part(&mut self, bytes: &[u8]) -> io::Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        if let Some(metadata) = self.metadata.take() {
            *self.started = true;
            let cors = self.cors.as_str();
            write!(
                self.output,
                "HTTP/1.1 200 OK\r\n{cors}Access-Control-Expose-Headers: X-Oasis7-Blob-Metadata\r\nX-Oasis7-Blob-Metadata: {metadata}\r\nContent-Type: application/octet-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
            )?;
        }
        // The read owns the paid CAS phase. Keep the header slot until its
        // final owned metadata bytes have left the writer.
        drop(self.admission.take());
        write!(self.output, "{:x}\r\n", bytes.len())?;
        self.output.write_all(bytes)?;
        self.output.write_all(b"\r\n")
    }

    fn finish(&mut self) -> io::Result<()> {
        self.abort();
        *self.cors = String::new();
        if !*self.started {
            return Err(io::ErrorKind::InvalidData.into());
        }
        self.output.write_all(b"0\r\n\r\n")
    }

    fn abort(&mut self) {
        drop(self.metadata.take());
        drop(self.admission.take());
    }
}

#[cfg(test)]
mod header_transport_tests {
    use super::{HEADER_LIMIT, read_head};
    use std::io::{self, Cursor, Read};

    #[test]
    fn read_head_stops_before_the_same_input_body() {
        let head = b"POST /v1/blobs HTTP/1.1\r\nHost: localhost\r\n\r\n";
        let body = b"\xff\r\n\r\nbody";
        let mut input = Cursor::new([head.as_slice(), body.as_slice()].concat());
        assert_eq!(read_head(&mut input).unwrap(), head);
        let mut unread = Vec::new();
        input.read_to_end(&mut unread).unwrap();
        assert_eq!(unread, body);
    }

    #[test]
    fn read_head_keeps_the_existing_length_and_io_status_order() {
        let invalid = b"GET / HTTP/1.1\r\nX-Header: \xff";
        let complete = [invalid.as_slice(), b"\r\n\r\n"].concat();
        assert_eq!(read_head(&mut complete.as_slice()), Err(400));
        assert_eq!(read_head(&mut invalid.as_slice()), Err(400));

        for kind in [io::ErrorKind::TimedOut, io::ErrorKind::WouldBlock] {
            let mut timed_out = invalid.as_slice().chain(TestReadError(kind));
            assert_eq!(read_head(&mut timed_out), Err(408));
        }

        let mut full = vec![b'x'; HEADER_LIMIT];
        full[0] = 0xff;
        let mut capped = Cursor::new(full);
        assert_eq!(read_head(&mut capped), Err(413));
        assert_eq!(capped.position(), HEADER_LIMIT as u64);
        capped.get_mut()[0] = b'G';
        capped.get_mut()[HEADER_LIMIT - 4..].copy_from_slice(b"\r\n\r\n");
        capped.set_position(0);
        assert_eq!(read_head(&mut capped).unwrap().len(), HEADER_LIMIT);
    }

    struct TestReadError(io::ErrorKind);

    impl Read for TestReadError {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(self.0.into())
        }
    }
}
