//! Authenticated CAS GET transport; stream metadata is provisional until EOF.
use crate::{
    orthogonal_auth::AuthorizedBlobRead,
    orthogonal_blob::{BlobError, BlobProvider, CurrentWorld, ReadTransportSink},
};
use oasis7_cas::verified_retention::{OrdinaryPhase, RetentionError};
use oasis7_client_api::{
    orthogonal_blob_read::ExpectedReadMetadata,
    orthogonal_control::{BlobReadRequest, MAX_CONTROL_BYTES},
    world_service::SignedReadRequest,
};
use oasis7_proto::{memory_budget::OrdinaryReservation, orthogonal_intent::SessionDelegationCert};
use serde::Deserialize;
use std::{
    fmt,
    io::{self, Read, Write},
    net::{Shutdown, TcpStream},
    time::{Duration, Instant},
};

#[cfg(target_os = "linux")]
// dark: #8602, the standalone authority reader precedes any listener wiring.
#[allow(
    dead_code,
    reason = "standalone authority carrier has no active route yet"
)]
#[path = "orthogonal_authority_read_http.rs"]
mod authority_read_http;
#[cfg(target_os = "linux")]
// dark: #8602
pub use authority_read_http::NativeResumeReply;
#[cfg(target_os = "linux")]
pub(crate) use authority_read_http::write_control;
impl CorsHeaders<'_> {
    #[cfg(target_os = "linux")]
    pub(crate) fn origin(&self) -> Option<&str> {
        self.0
    }
}
#[path = "orthogonal_blob_compact_fields.rs"]
pub(crate) mod compact_fields;
#[path = "orthogonal_blob_head_fields.rs"]
mod head_fields;
#[path = "orthogonal_blob_head_hex.rs"]
mod head_hex;
#[path = "orthogonal_blob_head_semantics.rs"]
mod head_semantics;
#[path = "orthogonal_blob_header_admission.rs"]
mod header_admission;
#[path = "orthogonal_blob_header_framing.rs"]
mod header_framing;
#[path = "orthogonal_blob_origin_match.rs"]
mod origin_match;
#[path = "orthogonal_blob_request_line.rs"]
mod request_line;
#[cfg(target_os = "linux")]
// dark: #8602, attach funded record input to the native TLS carrier.
#[allow(
    dead_code,
    reason = "bounded TLS record input precedes listener wiring"
)]
#[path = "orthogonal_blob_tls13_input.rs"]
pub(crate) mod tls13_input;
pub(crate) use head_fields::NativeContentType;
use head_fields::{AuthorityEvent, AuthorityField, HeadFields};
use head_hex::HexPayload;
use head_semantics::HeadScan;
use header_admission::HeaderPool;
pub(crate) use header_admission::{Admission, HeaderBytes};
#[path = "orthogonal_blob_h1_carrier.rs"]
mod h1_carrier;
pub(crate) use h1_carrier::{H1Carrier, H1Slot};
use header_framing::HeaderProgress;
use origin_match::MAX_ORIGINS;
#[cfg(target_os = "linux")]
pub(crate) use request_line::BrowserPath;
pub(crate) use request_line::{BlobMethod, BlobRoute};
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
    pub(crate) head_deadline: Option<Instant>,
    pub(crate) socket: &'a mut TcpStream,
    pub(crate) deadline: Instant,
}
impl Timed<'_> {
    // Each entry point sets blocking mode first. A timed socket wait can
    // return WouldBlock on Unix even if timer rounding leaves time on our
    // clock. Nonblocking peeks and capacity errors never use this adapter.
    fn socket_error(error: io::Error) -> io::Error {
        if error.kind() == io::ErrorKind::WouldBlock {
            io::ErrorKind::TimedOut.into()
        } else {
            error
        }
    }

    pub(crate) fn remaining(&self) -> io::Result<Duration> {
        let limit = self
            .head_deadline
            .map_or(self.deadline, |head| head.min(self.deadline));
        let left = limit.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(left)
    }
}
impl Read for Timed<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.socket.set_read_timeout(Some(self.remaining()?))?;
        self.socket.read(bytes).map_err(Self::socket_error)
    }
}
impl Write for Timed<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.socket.set_write_timeout(Some(self.remaining()?))?;
        self.socket.write(bytes).map_err(Self::socket_error)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.socket.flush()
    }
}
fn is_lower_hex(bytes: &[u8]) -> bool {
    bytes
        .iter()
        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
}

pub(crate) struct Request<'slot> {
    cid: [u8; 32],
    raw: Option<HeaderBytes<'slot>>,
    certificate: Option<HeaderBytes<'slot>>,
    options: bool,
}

impl Request<'_> {
    fn raw(&self) -> &[u8] {
        self.raw.as_deref().unwrap_or_default()
    }

    fn certificate(&self) -> &[u8] {
        self.certificate.as_deref().unwrap_or_default()
    }
}

#[derive(Default)]
pub(crate) struct AuthorityPayloads<'slot> {
    pub(crate) signed_request: Option<Result<HeaderBytes<'slot>>>,
    pub(crate) certificate: Option<Result<HeaderBytes<'slot>>>,
}

impl<'slot> AuthorityPayloads<'slot> {
    fn observe(
        &mut self,
        method: BlobMethod,
        route: &BlobRoute,
        event: AuthorityEvent,
        data: bool,
        admission: &'slot Admission<'_>,
        active: &mut Option<HexPayload<'slot>>,
    ) {
        let field = match event {
            AuthorityEvent::Value(field, _) | AuthorityEvent::End(field) => field,
        };
        match (method, route) {
            (BlobMethod::Get | BlobMethod::Options, BlobRoute::Read(_)) => {}
            (BlobMethod::Get, BlobRoute::Resume | BlobRoute::View) if data => {}
            (BlobMethod::Get, BlobRoute::Authority)
                if data && field == AuthorityField::SignedRequest => {}
            (BlobMethod::Post, BlobRoute::Upload) if data => {}
            (BlobMethod::Post, BlobRoute::Presign | BlobRoute::Intent)
                if data && field == AuthorityField::Certificate => {}
            _ => return,
        }
        self.observe_control(event, admission, active);
    }

    fn observe_control(
        &mut self,
        event: AuthorityEvent,
        admission: &'slot Admission<'_>,
        active: &mut Option<HexPayload<'slot>>,
    ) {
        let field = match event {
            AuthorityEvent::Value(field, _) | AuthorityEvent::End(field) => field,
        };
        let limit = match field {
            AuthorityField::SignedRequest => 4096,
            AuthorityField::Certificate => 256,
        };
        match event {
            AuthorityEvent::Value(_, byte) => active
                .get_or_insert_with(|| HexPayload::new(limit))
                .feed(byte, admission),
            AuthorityEvent::End(_) => {
                let payload = active
                    .take()
                    .unwrap_or_else(|| HexPayload::new(limit))
                    .finish(admission);
                match field {
                    AuthorityField::SignedRequest => self.signed_request = Some(payload),
                    AuthorityField::Certificate => self.certificate = Some(payload),
                }
            }
        }
    }
}

/// Renders the matched configuration entry without retaining request bytes.
#[derive(Clone, Copy, Default)]
pub(crate) struct CorsHeaders<'origin>(Option<&'origin str>);

impl fmt::Display for CorsHeaders<'_> {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(origin) = self.0 {
            write!(
                output,
                "Access-Control-Allow-Origin: {origin}\r\nVary: Origin\r\n"
            )?;
        }
        Ok(())
    }
}

pub(crate) struct StagedHead<'origin, 'slot, 'pool> {
    scan: HeadScan<'origin>,
    data: bool,
    authorities: AuthorityPayloads<'slot>,
    active: Option<HexPayload<'slot>>,
    admission: &'slot Admission<'pool>,
}

impl<'origin, 'slot, 'pool> StagedHead<'origin, 'slot, 'pool> {
    pub(crate) fn new(
        origins: &'origin [String],
        data: bool,
        admission: &'slot Admission<'pool>,
    ) -> Self {
        Self {
            scan: HeadScan::new(origins),
            authorities: AuthorityPayloads::default(),
            data,
            active: None,
            admission,
        }
    }

    /// Consume only the header prefix, retaining the caller's body suffix.
    pub(crate) fn feed(&mut self, chunk: &[u8]) -> (usize, HeaderProgress) {
        let admission = self.admission;
        let Self {
            scan,
            data,
            authorities,
            active,
            ..
        } = self;
        scan.feed(chunk, |method, route, event| {
            authorities.observe(method, route, event, *data, admission, active);
        })
    }

    pub(crate) fn parse(
        self,
        cors: &mut CorsHeaders<'origin>,
    ) -> Result<(Head, AuthorityPayloads<'slot>)> {
        let head = self.scan.finish(self.data, |origin| {
            if let Some(origin) = origin {
                cors.0 = Some(origin);
            }
        })?;
        Ok((head, self.authorities))
    }
}

pub(crate) fn read_head<'origin, 'slot, 'pool>(
    input: &mut impl Read,
    origins: &'origin [String],
    admission: &'slot Admission<'pool>,
    data: bool,
) -> Result<StagedHead<'origin, 'slot, 'pool>> {
    let mut staged = StagedHead::new(origins, data, admission);
    read_header_into(input, |byte| staged.feed(&[byte]).1)?;
    Ok(staged)
}

fn read_header_into(
    input: &mut impl Read,
    mut consume: impl FnMut(u8) -> HeaderProgress,
) -> Result<()> {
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
        match consume(byte[0]) {
            HeaderProgress::Incomplete => {}
            HeaderProgress::Complete => return Ok(()),
            HeaderProgress::InvalidUtf8 => return Err(400),
            HeaderProgress::TooLarge => return Err(413),
        }
    }
}

pub(crate) struct Head {
    pub(crate) method: BlobMethod,
    pub(crate) route: BlobRoute,
    pub(crate) fields: HeadFields,
}

pub(crate) fn get_request<'slot>(
    head: Head,
    authorities: AuthorityPayloads<'slot>,
) -> Result<Request<'slot>> {
    let Head {
        method,
        route,
        fields,
    } = head;
    let BlobRoute::Read(cid) = route else {
        return Err(404);
    };
    let options = method == BlobMethod::Options;
    if method != BlobMethod::Get && !options {
        return Err(405);
    }
    if fields.has_upload_token() || !fields.content_length_is_zero_or_missing() {
        return Err(400);
    }
    if options {
        if !fields.matches_preflight_method(BlobMethod::Get) {
            return Err(400);
        }
        if !fields.allows_requested_headers(compact_fields::HeaderList::Get) {
            return Err(400);
        }
    }
    let request = Request {
        cid,
        raw: authorities.signed_request.transpose()?,
        certificate: authorities.certificate.transpose()?,
        options,
    };
    if !options
        && (request.raw().is_empty()
            || SessionDelegationCert::decode(request.certificate()).is_err())
    {
        return Err(400);
    }
    Ok(request)
}

fn request<'origin, 'slot>(
    input: &mut Timed<'_>,
    origins: &'origin [String],
    cors: &mut CorsHeaders<'origin>,
    admission: &'slot Admission<'_>,
) -> Result<Request<'slot>> {
    let (head, authorities) = read_head(input, origins, admission, false)?.parse(cors)?;
    get_request(head, authorities)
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
    headers: HeaderPool,
    _memory: OrdinaryReservation,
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
        let mut memory = provider
            .reserve_transport_ordinary(HTTP_ADMISSION_BYTES)
            .map_err(|_| "HTTP admission budget")?;
        let configuration = origins.iter().fold(
            key.capacity()
                .saturating_add(
                    origins
                        .capacity()
                        .saturating_mul(std::mem::size_of::<String>()),
                )
                .saturating_add(std::mem::size_of::<Self>() - HeaderPool::INLINE_BYTES),
            |n, s| n.saturating_add(s.capacity()),
        );
        if key != hex::encode(signer.verifying_key().to_bytes())
            || configuration > 8192
            || origins.len() > MAX_ORIGINS
            || timeout.is_zero()
            || timeout > Duration::from_secs(120)
            || origins.iter().any(|v| !trusted_origin(v))
        {
            return Err("invalid download HTTP configuration".into());
        }
        let headers = HeaderPool::new(provider, &mut memory)?;
        Ok(Self {
            provider,
            current,
            signer,
            key,
            origins,
            timeout,
            headers,
            _memory: memory,
        })
    }
    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn returned_header_peaks(&self) -> [usize; 8] {
        self.headers.returned_peaks()
    }
    #[cfg(test)]
    pub(crate) fn active_headers(&self) -> usize {
        self.headers.active()
    }
    pub(crate) fn admit(&self) -> Result<Admission<'_>> {
        self.headers.admit()
    }
    pub fn serve_connection(&self, socket: &mut TcpStream) -> io::Result<()> {
        let result = (|| {
            socket.set_nonblocking(false)?;
            let mut timed = Timed {
                head_deadline: None,
                socket,
                deadline: Instant::now() + self.timeout,
            };
            let mut started = false;
            let mut cors = CorsHeaders::default();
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

    fn serve<'origin>(
        &'origin self,
        output: &mut Timed<'_>,
        started: &mut bool,
        cors: &mut CorsHeaders<'origin>,
    ) -> Result<()> {
        let admission = self.admit()?;
        let request = request(output, &self.origins, cors, &admission)?;
        let Some(prepared) = self.prepare_read(output, started, cors, request)? else {
            return Ok(());
        };
        self.serve_read(output, started, cors, prepared, H1Slot::Plain(admission))
    }

    pub(crate) fn prepare_read(
        &self,
        output: &mut impl H1Carrier,
        started: &mut bool,
        cors: &CorsHeaders<'_>,
        request: Request<'_>,
    ) -> Result<Option<PreparedRead>> {
        output.check_end()?;
        if request.options {
            *started = true;
            write!(output, "HTTP/1.1 204 No Content\r\n{cors}Access-Control-Allow-Methods: GET\r\nAccess-Control-Allow-Headers: X-Oasis7-Signed-Request, X-Oasis7-Session-Certificate\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").map_err(|_| 408_u16)?;
            return Ok(None);
        }
        self.authorize_read(request).map(Some)
    }

    fn authorize_read(&self, request: Request<'_>) -> Result<PreparedRead> {
        // The closed typed envelope checks unknown and duplicate fields before
        // giving the request to the strict signature and session authority.
        let raw = request.raw();
        let shape: ClosedRead = serde_json::from_slice(raw).map_err(|_| 400_u16)?;
        if shape.subject_public_key.len() != 64
            || shape.signature_hex.len() != 128
            || shape.request.byte_len == 0
            || request.cid != shape.request.cid
        {
            return Err(400);
        }
        let signed = SignedReadRequest {
            request: shape.request,
            subject_public_key: shape.subject_public_key,
            signature_hex: shape.signature_hex,
        };
        let (token, world, tick) = self
            .current
            .with_current(|a| {
                if raw.len() > MAX_CONTROL_BYTES {
                    return Err(BlobError::Authority("control JSON malformed".into()));
                }
                Ok((
                    a.authorize_signed_blob_read(signed, request.certificate())
                        .map_err(BlobError::Authority)?,
                    a.identity().clone(),
                    a.tick(),
                ))
            })
            .map_err(storage)?;
        let raw_len = raw.len();
        let raw_digest = *blake3::hash(raw).as_bytes();
        drop(request);
        let expected = ExpectedReadMetadata::from_owned_raw_digest(
            world,
            &self.key,
            raw_len,
            raw_digest,
            token.request().cid,
            token.request().byte_len,
        )
        .map_err(|_| 503_u16)?;
        Ok(PreparedRead {
            token,
            expected,
            tick,
        })
    }

    pub(crate) fn serve_read(
        &self,
        output: &mut impl H1Carrier,
        started: &mut bool,
        cors: &mut CorsHeaders<'_>,
        prepared: PreparedRead,
        admission: H1Slot<'_>,
    ) -> Result<()> {
        let PreparedRead {
            token,
            expected,
            tick,
        } = prepared;
        match admission {
            H1Slot::Plain(slot) => {
                let metadata = expected
                    .sign_with_backing(tick, self.signer, |length| {
                        slot.owned_zeroed_buffer(length)
                            .map_err(|_| "download metadata backing unavailable".to_owned())
                    })
                    .map_err(|_| 503_u16)?;
                drop(expected);
                self.stream_read(output, started, cors, token, metadata, |_, _, _, _| Ok(()))
            }
            #[cfg(target_os = "linux")]
            H1Slot::Native(slot) => {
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
                self.stream_read(
                    output,
                    started,
                    cors,
                    token,
                    metadata,
                    |output, metadata, provider, phase| {
                        output.begin_download(provider.phase_account(phase, 32 * 1024)?, metadata)
                    },
                )
            }
        }
    }
    fn stream_read<W: H1Carrier, B: AsRef<[u8]>>(
        &self,
        output: &mut W,
        started: &mut bool,
        cors: &mut CorsHeaders<'_>,
        token: AuthorizedBlobRead,
        metadata: B,
        begin: BeginRead<W, B>,
    ) -> Result<()> {
        let mut sink = HttpReadSink {
            begin,
            provider: self.provider,
            output,
            started,
            cors,
            metadata: Some(ReadMetadataHeader(metadata)),
        };
        self.provider
            .read_transport_sink(self.current, &token, &mut sink)
            .map_err(storage)?;
        Ok(())
    }
}

// Authority releases the request backings before response output is admitted
// from that same header slot.
pub(crate) struct PreparedRead {
    token: AuthorizedBlobRead,
    expected: ExpectedReadMetadata,
    tick: u64,
}

/// Retain the original signed serialization until the writer emits the header.
struct ReadMetadataHeader<B>(B);

impl<B: AsRef<[u8]>> fmt::Display for ReadMetadataHeader<B> {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        const SOURCE_BYTES: usize = 512;
        let mut hex = [0; SOURCE_BYTES * 2];
        for bytes in self.0.as_ref().chunks(SOURCE_BYTES) {
            let encoded = &mut hex[..bytes.len() * 2];
            hex::encode_to_slice(bytes, encoded).map_err(|_| fmt::Error)?;
            output.write_str(std::str::from_utf8(encoded).map_err(|_| fmt::Error)?)?;
        }
        Ok(())
    }
}

type BeginRead<W, B> = fn(&mut W, &mut B, &BlobProvider, &mut OrdinaryPhase) -> io::Result<()>;
struct HttpReadSink<'output, 'origin, W, B> {
    begin: BeginRead<W, B>,
    provider: &'output BlobProvider,
    output: &'output mut W,
    started: &'output mut bool,
    cors: &'output mut CorsHeaders<'origin>,
    metadata: Option<ReadMetadataHeader<B>>,
}

impl<W: Write, B: AsRef<[u8]>> ReadTransportSink for HttpReadSink<'_, '_, W, B> {
    fn begin_phase(&mut self, phase: &mut OrdinaryPhase) -> io::Result<()> {
        let metadata = self.metadata.as_mut().ok_or(io::ErrorKind::InvalidData)?;
        (self.begin)(self.output, &mut metadata.0, self.provider, phase)
    }

    fn part(&mut self, bytes: &[u8]) -> io::Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        if let Some(metadata) = self.metadata.take() {
            *self.started = true;
            let cors = *self.cors;
            write!(
                self.output,
                "HTTP/1.1 200 OK\r\n{cors}Access-Control-Expose-Headers: X-Oasis7-Blob-Metadata\r\nX-Oasis7-Blob-Metadata: {metadata}\r\nContent-Type: application/octet-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
            )?;
        }
        write!(self.output, "{:x}\r\n", bytes.len())?;
        self.output.write_all(bytes)?;
        self.output.write_all(b"\r\n")
    }

    fn finish(&mut self) -> io::Result<()> {
        self.abort();
        *self.cors = CorsHeaders::default();
        if !*self.started {
            return Err(io::ErrorKind::InvalidData.into());
        }
        self.output.write_all(b"0\r\n\r\n")
    }

    fn abort(&mut self) {
        drop(self.metadata.take());
    }
}

#[cfg(test)]
mod metadata_header_tests {
    use super::*;
    use oasis7_client_api::orthogonal_blob_read::MAX_METADATA_BYTES;

    #[test]
    fn signed_metadata_hex_is_exact_across_fixed_writer_chunks() {
        let raw = (0..MAX_METADATA_BYTES)
            .map(|byte| byte as u8)
            .collect::<Vec<_>>();
        let mut output = [0xa5; MAX_METADATA_BYTES * 2];
        for length in [0, 1, 255, 511, 512, 513, 1256, MAX_METADATA_BYTES] {
            output.fill(0xa5);
            let expected = hex::encode(&raw[..length]);
            let metadata = ReadMetadataHeader(raw[..length].to_vec());
            let mut writer = io::Cursor::new(output.as_mut_slice());
            write!(writer, "{metadata}").unwrap();
            let written = writer.position() as usize;
            assert_eq!(written, expected.len());
            assert_eq!(&output[..written], expected.as_bytes());
            assert!(output[written..].iter().all(|&byte| byte == 0xa5));
        }

        let expected = hex::encode(&raw);
        let metadata = ReadMetadataHeader(raw);
        let mut writer = io::Cursor::new(&mut output[..MAX_METADATA_BYTES * 2 - 1]);
        assert_eq!(
            write!(writer, "{metadata}").unwrap_err().kind(),
            io::ErrorKind::WriteZero
        );
        let written = writer.position() as usize;
        assert_eq!(written, expected.len() - 1);
        assert_eq!(&output[..written], &expected.as_bytes()[..written]);
    }
}

#[cfg(test)]
mod header_transport_tests {
    use super::{HeadScan, Result, header_framing::HEADER_LIMIT, read_header_into};
    use std::io::{self, Cursor, Read};

    fn read_head(input: &mut impl Read) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        let mut scan = HeadScan::new(&[]);
        read_header_into(input, |byte| {
            bytes.push(byte);
            scan.feed(&[byte], |_, _, _| {}).1
        })?;
        Ok(bytes)
    }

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
        assert_eq!(read_head(&mut complete.as_slice()).err(), Some(400));
        assert_eq!(read_head(&mut invalid.as_slice()).err(), Some(400));

        for kind in [io::ErrorKind::TimedOut, io::ErrorKind::WouldBlock] {
            let mut timed_out = invalid.as_slice().chain(TestReadError(kind));
            assert_eq!(read_head(&mut timed_out).err(), Some(408));
        }

        let mut full = vec![b'x'; HEADER_LIMIT];
        full[0] = 0xff;
        let mut capped = Cursor::new(full);
        assert_eq!(read_head(&mut capped).err(), Some(413));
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

#[cfg(test)]
#[path = "orthogonal_blob_gateway_head_tests.rs"]
mod gateway_head_tests;
