//! Authenticated CAS GET transport; stream metadata is provisional until EOF.
use crate::orthogonal_blob::{BlobError, BlobProvider, CurrentWorld};
use oasis7_cas::verified_retention::RetentionError;
use oasis7_client_api::{
    orthogonal_blob_read::ExpectedReadMetadata, orthogonal_control::BlobReadRequest,
};
use oasis7_proto::{memory_budget::MemoryReservation, orthogonal_intent::SessionDelegationCert};
use serde::Deserialize;
use std::{
    io::{self, Read, Write},
    net::{Shutdown, TcpStream},
    time::{Duration, Instant},
};

#[path = "orthogonal_blob_compact_fields.rs"]
pub(crate) mod compact_fields;
#[path = "orthogonal_blob_head_fields.rs"]
mod head_fields;
#[path = "orthogonal_blob_head_hex.rs"]
mod head_hex;
#[path = "orthogonal_blob_header_admission.rs"]
mod header_admission;
#[path = "orthogonal_blob_header_framing.rs"]
pub(crate) mod header_framing;
#[path = "orthogonal_blob_origin_match.rs"]
mod origin_match;
#[path = "orthogonal_blob_request_line.rs"]
mod request_line;
use head_fields::HeadFields;
use head_hex::HexField;
use header_admission::HeaderPool;
pub(crate) use header_admission::{Admission, HeaderBytes};
use header_framing::{HEADER_LIMIT, HeaderFraming, HeaderProgress};
use origin_match::{MAX_ORIGINS, OriginMatch};
use request_line::RequestLine;
pub(crate) use request_line::{BlobMethod, BlobRoute};

const HEADER_CHARGE: usize = 24 * 1024;
/// Same-parent startup admission for configuration and eight complete header/wait slots.
pub const HTTP_ADMISSION_BYTES: usize = 8192 + 8 * HEADER_CHARGE + 16 * 4096;
pub(crate) type Result<T> = std::result::Result<T, u16>;
pub(crate) fn storage(error: BlobError) -> u16 {
    storage_failure(crate::orthogonal_blob::ReadFailure::Blob(&error))
}
pub(crate) fn storage_failure(error: crate::orthogonal_blob::ReadFailure<'_>) -> u16 {
    use crate::orthogonal_blob::ReadFailure;
    let retained = match error {
        ReadFailure::Blob(BlobError::Authority(_)) => return 403,
        ReadFailure::Blob(BlobError::Retention(error)) | ReadFailure::Retention(error) => error,
        ReadFailure::Blob(_) => return 503,
    };
    match retained {
        RetentionError::Backpressure => 429,
        RetentionError::MissingBlob => 422,
        _ => 503,
    }
}
/// Carrier operations used by the single data-service authorization kernel.
/// Implementations enforce the absolute deadline and inspect already pending
/// input without consuming or accepting a second request.
pub(crate) trait Transport: Read + Write {
    fn remaining(&self) -> io::Result<Duration>;
    fn deadline_mut(&mut self) -> &mut Instant;
    fn reject_extra(&mut self) -> Result<()>;
    /// Enter the actual read phase before the original decoder allocates.
    /// A TLS implementation transfers its physical source before returning.
    fn begin_read_phase(
        &mut self,
        phase: &mut oasis7_cas::verified_retention::OrdinaryPhase,
    ) -> io::Result<()>;
    /// Move inbound carrier backing to the actual CAS upload phase before any body IO.
    fn begin_upload_input(
        &mut self,
        phase: &mut oasis7_cas::verified_retention::OrdinaryPhase,
    ) -> io::Result<()>;
    /// Destroy upload input backing before publication, rejection or unwind.
    /// This performs no IO and leaves terminal response delivery available.
    fn release_upload_input(&mut self);
    /// Flush the final TLS record/close notification to the real socket.
    fn finish_response(&mut self) -> io::Result<()>;
    /// No IO; destroy the actual flow and its backing owners. Idempotent.
    fn abort_response(&mut self);
    fn can_respond(&self) -> bool;
}

pub(crate) struct Timed<'a> {
    pub(crate) socket: &'a mut TcpStream,
    pub(crate) deadline: Instant,
}
impl Transport for Timed<'_> {
    fn begin_read_phase(
        &mut self,
        _: &mut oasis7_cas::verified_retention::OrdinaryPhase,
    ) -> io::Result<()> {
        Ok(())
    }
    fn begin_upload_input(
        &mut self,
        _: &mut oasis7_cas::verified_retention::OrdinaryPhase,
    ) -> io::Result<()> {
        Ok(())
    }
    fn release_upload_input(&mut self) {}
    fn finish_response(&mut self) -> io::Result<()> {
        self.flush()
    }
    fn abort_response(&mut self) {}
    fn can_respond(&self) -> bool {
        true
    }
    fn deadline_mut(&mut self) -> &mut Instant {
        &mut self.deadline
    }
    fn remaining(&self) -> io::Result<Duration> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(left)
    }
    fn reject_extra(&mut self) -> Result<()> {
        self.socket.set_nonblocking(true).map_err(|_| 503_u16)?;
        let extra = self.socket.peek(&mut [0]);
        self.socket.set_nonblocking(false).map_err(|_| 503_u16)?;
        match extra {
            Ok(n) if n > 0 => Err(400),
            Err(error) if error.kind() != io::ErrorKind::WouldBlock => Err(400),
            _ => Ok(()),
        }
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
/// No-IO cleanup remains inside the caller's header/phase/slot lifetime,
/// including a rejection, a disabled writer after admission failure, and unwind.
pub(crate) fn with_transport_cleanup<T: Transport, R>(
    output: &mut T,
    run: impl FnOnce(&mut T) -> R,
) -> R {
    struct Cleanup<'a, T: Transport>(&'a mut T);
    impl<T: Transport> Drop for Cleanup<'_, T> {
        fn drop(&mut self) {
            self.0.abort_response();
        }
    }
    let cleanup = Cleanup(output);
    run(cleanup.0)
}
/// Release any partially transferred input before the upload phase and slot can drop.
pub(crate) fn with_upload_input<T: Transport, R>(
    output: &mut T,
    run: impl FnOnce(&mut T) -> R,
) -> R {
    struct Cleanup<'a, T: Transport>(&'a mut T);
    impl<T: Transport> Drop for Cleanup<'_, T> {
        fn drop(&mut self) {
            self.0.release_upload_input();
        }
    }
    let cleanup = Cleanup(output);
    run(cleanup.0)
}

/// The physical flow dies inside the caller's lease/slot scope on success,
/// IO error and unwind. No delivery assertion is inferred from a callback flag.
pub(crate) fn finish_output<T: Transport>(
    output: &mut T,
    write: impl FnOnce(&mut T) -> io::Result<()>,
) -> io::Result<()> {
    with_transport_cleanup(output, |output| {
        write(output)?;
        output.finish_response()
    })
}

/// Header admission outlives inner parsing/authorization errors and their
/// actual rejection write. IO handoff takes this same owner, never a new slot.
pub(crate) fn transport_storage_status(error: oasis7_transport_storage::Error<io::Error>) -> u16 {
    match error {
        oasis7_transport_storage::Error::Work(error)
            if matches!(
                error.kind(),
                io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
            ) =>
        {
            408
        }
        _ => 503,
    }
}
pub(crate) struct HeaderScope<'a> {
    pub(crate) terminal_error: Option<io::Error>,
    pub(crate) admission: Option<Admission<'a>>,
}
/// Response text is destroyed before its associated header slot is retired.
#[derive(Default)]
pub(crate) struct Cors<'a>(Option<&'a str>);
impl std::fmt::Display for Cors<'_> {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(origin) = self.0 {
            write!(
                out,
                "Access-Control-Allow-Origin: {origin}\r\nVary: Origin\r\n"
            )?;
        }
        Ok(())
    }
}
pub(crate) struct HeaderResponse<'a> {
    pub(crate) cors: Cors<'a>,
    pub(crate) scope: HeaderScope<'a>,
}
impl HeaderResponse<'_> {
    pub(crate) fn new() -> Self {
        Self {
            cors: Cors::default(),
            scope: HeaderScope::new(),
        }
    }
}
impl HeaderScope<'_> {
    pub(crate) fn new() -> Self {
        Self {
            admission: None,
            terminal_error: None,
        }
    }
}
pub(crate) struct Request {
    cid: [u8; 32],
    pub(crate) raw: HeaderBytes,
    pub(crate) certificate: HeaderBytes,
    pub(crate) options: bool,
}
pub(crate) fn decode_header_hex(
    value: &str,
    limit: usize,
    admission: &Admission<'_>,
    carrier: &impl Transport,
) -> Result<HeaderBytes> {
    // Length and syntax keep their existing precedence before storage admission.
    let length = HexField::validate(value.as_bytes(), limit)?;
    let mut bytes = admission
        .bytes(length, |_, _| carrier.remaining().map(|_| ()))
        .map_err(transport_storage_status)?;
    let mut decoder = HexField::new(limit);
    for byte in value.bytes() {
        decoder.feed(byte, |byte| {
            bytes
                .push(byte, |_, _| carrier.remaining().map(|_| ()))
                .map_err(transport_storage_status)
        })?;
    }
    decoder.finish()?;
    Ok(bytes)
}
pub(crate) fn read_presign_bytes(
    length: usize,
    admission: &Admission<'_>,
    carrier: &mut impl Transport,
) -> Result<HeaderBytes> {
    let mut bytes = admission
        .bytes(length, |_, _| carrier.remaining().map(|_| ()))
        .map_err(transport_storage_status)?;
    bytes
        .extend_zeroed(length, |_, _| carrier.remaining().map(|_| ()))
        .map_err(transport_storage_status)?;
    carrier.read_exact(&mut bytes).map_err(|_| 408_u16)?;
    Ok(bytes)
}
pub(crate) fn read_head(
    input: &mut impl Transport,
    scope: &HeaderScope<'_>,
) -> Result<HeaderBytes> {
    let admission = scope.admission.as_ref().ok_or(503_u16)?;
    let mut bytes = admission
        .bytes(HEADER_LIMIT, |_, _| input.remaining().map(|_| ()))
        .map_err(transport_storage_status)?;
    let mut framing = HeaderFraming::new();
    loop {
        // The current Read contract cannot return bytes to the transport.
        // Future record carriers can send the full slice to HeaderFraming.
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
        bytes
            .push(byte[0], |_, _| input.remaining().map(|_| ()))
            .map_err(transport_storage_status)?;
        match framing.feed(&byte).1 {
            HeaderProgress::Incomplete => {}
            HeaderProgress::Complete => return Ok(bytes),
            HeaderProgress::InvalidUtf8 => return Err(400),
            HeaderProgress::TooLarge => return Err(413),
        }
    }
}
pub(crate) struct Head<'a> {
    pub(crate) method: BlobMethod,
    pub(crate) route: BlobRoute,
    pub(crate) fields: HeadFields<'a>,
}
// Kept separate from request/field validation: the original complete Origin
// pass has higher business-error priority than either of those later phases.
fn visit_origin_line<'o>(
    line: &str,
    origins: &'o [String],
    origin: &mut Option<&'o str>,
) -> Result<()> {
    if let Some((name, value)) = line.split_once(':')
        && name.trim().eq_ignore_ascii_case("origin")
    {
        if name != name.trim() || origin.is_some() {
            return Err(400);
        }
        let value = value.strip_prefix(' ').unwrap_or(value);
        let mut candidate = OriginMatch::new(origins);
        candidate.feed(value.as_bytes());
        let allowed = candidate.finish().ok_or(403_u16)?;
        *origin = Some(allowed);
    }
    Ok(())
}
fn field_parts(line: &str) -> Result<(&str, &str)> {
    let (name, value) = line.split_once(':').ok_or(400_u16)?;
    if name.is_empty()
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
        || !value.bytes().all(|b| (32..=126).contains(&b))
    {
        return Err(400);
    }
    Ok((name, value))
}
#[cfg(test)]
pub(crate) fn parse_head<'a>(
    bytes: &'a [u8],
    origins: &[String],
    cors: &mut String,
    data: bool,
) -> Result<Head<'a>> {
    parse_head_with_origin(bytes, origins, data, |origin| {
        if let Some(origin) = origin {
            *cors = format!("Access-Control-Allow-Origin: {origin}\r\nVary: Origin\r\n");
        }
    })
}
pub(crate) fn parse_borrowed_head<'a, 'o>(
    bytes: &'a [u8],
    origins: &'o [String],
    cors: &mut Cors<'o>,
    data: bool,
) -> Result<Head<'a>> {
    parse_head_with_origin(bytes, origins, data, |origin| cors.0 = origin)
}
fn parse_head_with_origin<'a, 'o>(
    bytes: &'a [u8],
    origins: &'o [String],
    data: bool,
    accept_origin: impl FnOnce(Option<&'o str>),
) -> Result<Head<'a>> {
    let text = std::str::from_utf8(bytes.strip_suffix(b"\r\n\r\n").ok_or(400_u16)?)
        .map_err(|_| 400_u16)?;
    let mut origin = None;
    for line in text.split("\r\n").skip(1) {
        visit_origin_line(line, origins, &mut origin)?;
    }
    accept_origin(origin);
    let mut lines = text.split("\r\n");
    let mut request = RequestLine::new();
    request.feed(lines.next().ok_or(400_u16)?.as_bytes());
    let (method, route) = request.finish()?;
    // Preserve the legacy GET entry's path/method rejection precedence.
    if !data {
        if !matches!(route, BlobRoute::Read(_)) {
            return Err(404);
        }
        if !matches!(method, BlobMethod::Get | BlobMethod::Options) {
            return Err(405);
        }
    }
    let mut fields = HeadFields::new();
    for line in lines {
        let (name, value) = field_parts(line)?;
        if fields
            .insert_native(name, value.strip_prefix(' ').unwrap_or(value), data)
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
        route,
        fields,
    })
}
pub(crate) fn get_request(
    head: Head<'_>,
    scope: &HeaderScope<'_>,
    carrier: &impl Transport,
) -> Result<Request> {
    let admission = scope.admission.as_ref().ok_or(503_u16)?;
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
    if fields.contains_key("x-oasis7-upload-token")
        || fields.get("content-length").is_some_and(|v| *v != "0")
    {
        return Err(400);
    }
    if options {
        if fields.get("access-control-request-method") != Some(&"GET") {
            return Err(400);
        }
        if let Some(headers) = fields.get("access-control-request-headers")
            && !compact_fields::RequestedHeaders::accepts(headers, compact_fields::HeaderList::Get)
        {
            return Err(400);
        }
    }
    let raw = decode_header_hex(
        fields
            .get("x-oasis7-signed-request")
            .copied()
            .unwrap_or_default(),
        4096,
        admission,
        carrier,
    )?;
    let certificate = decode_header_hex(
        fields
            .get("x-oasis7-session-certificate")
            .copied()
            .unwrap_or_default(),
        256,
        admission,
        carrier,
    )?;
    if !options && (raw.is_empty() || SessionDelegationCert::decode(&certificate).is_err()) {
        return Err(400);
    }
    Ok(Request {
        cid,
        raw,
        certificate,
        options,
    })
}
fn request<'o>(
    input: &mut impl Transport,
    origins: &'o [String],
    cors: &mut Cors<'o>,
    scope: &HeaderScope<'_>,
) -> Result<Request> {
    let bytes = read_head(input, scope)?;
    let head = parse_borrowed_head(&bytes, origins, cors, false)?;
    get_request(head, scope, input)
}
pub(crate) fn no_extra(input: &mut impl Transport) -> Result<()> {
    input.reject_extra()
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
                .saturating_add(std::mem::size_of::<Self>()),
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
            _memory: memory.downgrade(),
        })
    }
    #[cfg(test)]
    pub(crate) fn active_headers(&self) -> usize {
        self.headers.active()
    }
    pub(crate) fn admit(&self) -> Result<Admission<'_>> {
        self.headers.admit()
    }
    pub(crate) fn owns_admission(&self, admission: &Admission<'_>) -> bool {
        self.headers.owns(admission)
    }
    pub fn serve_connection(&self, socket: &mut TcpStream) -> io::Result<()> {
        let result = (|| {
            socket.set_nonblocking(false)?;
            let mut timed = Timed {
                socket,
                deadline: Instant::now() + self.timeout,
            };
            let mut started = false;
            let mut response = HeaderResponse::new();
            with_transport_cleanup(&mut timed, |timed| {
                let result =
                    self.serve(timed, &mut started, &mut response.cors, &mut response.scope);
                if let Some(error) = response.scope.terminal_error.take() {
                    return Err(error);
                }
                if let Err(status) = result
                    && !started
                    && timed.can_respond()
                {
                    finish_output(timed, |timed| {
                        write!(
                            timed,
                            "HTTP/1.1 {status} Rejected\r\n{}Content-Length: 0\r\nConnection: close\r\n{}\r\n",
                            response.cors,
                            if status == 429 {
                                "Retry-After: 1\r\n"
                            } else {
                                ""
                            }
                        )
                    })?;
                }
                Ok(())
            })
        })();
        let closed = socket.shutdown(Shutdown::Both);
        result.and(closed)
    }

    fn serve<'s>(
        &'s self,
        output: &mut impl Transport,
        started: &mut bool,
        cors: &mut Cors<'s>,
        header: &mut HeaderScope<'s>,
    ) -> Result<()> {
        header.admission = Some(self.admit()?);
        let request = request(output, &self.origins, cors, header)?;
        self.serve_read(output, started, cors, request, header, false)
    }
    pub(crate) fn serve_read(
        &self,
        output: &mut impl Transport,
        started: &mut bool,
        cors: &mut Cors<'_>,
        request: Request,
        header: &mut HeaderScope<'_>,
        retain_tail: bool,
    ) -> Result<()> {
        no_extra(output)?;
        if request.options {
            *started = true;
            finish_output(output, |output| write!(output, "HTTP/1.1 204 No Content\r\n{cors}Access-Control-Allow-Methods: GET\r\nAccess-Control-Allow-Headers: X-Oasis7-Signed-Request, X-Oasis7-Session-Certificate\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")).map_err(|_| 408_u16)?;
            return Ok(());
        }
        // Validate the closed fixed-size shape before the existing authority's
        // generic JSON pass, avoiding a large attacker-selected Value tree.
        let shape: ClosedRead = serde_json::from_slice(&request.raw).map_err(|_| 400_u16)?;
        if shape.subject_public_key.len() != 64
            || shape.signature_hex.len() != 128
            || shape.request.byte_len == 0
            || request.cid != shape.request.cid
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
        let signing_seed = zeroize::Zeroizing::new(self.signer.to_bytes());
        let mut secret = zeroize::Zeroizing::new([0; 64]);
        hex::encode_to_slice(signing_seed.as_slice(), secret.as_mut_slice())
            .map_err(|_| 503_u16)?;
        drop(signing_seed);
        let secret_text = std::str::from_utf8(secret.as_slice()).map_err(|_| 503_u16)?;
        let metadata = expected.sign(tick, secret_text).map_err(|_| 503_u16)?;
        drop(secret);
        let metadata = Some(hex::encode(metadata));
        drop(expected);
        drop(request);
        let mut sink = HttpReadSink {
            output,
            started,
            cors,
            metadata,
            admission: &mut header.admission,
            terminal_error: &mut header.terminal_error,
        };
        if retain_tail {
            self.provider
                .read_transport_leased_with_sink(self.current, &token, &mut sink)
        } else {
            self.provider
                .read_transport_with_sink(self.current, &token, &mut sink)
        }
        .map_err(storage)?;
        Ok(())
    }
}

struct HttpReadSink<'a, 's, 'o, T: Transport> {
    output: &'a mut T,
    started: &'a mut bool,
    cors: &'a mut Cors<'o>,
    metadata: Option<String>,
    admission: &'a mut Option<Admission<'s>>,
    terminal_error: &'a mut Option<io::Error>,
}
impl<T: Transport> crate::orthogonal_blob::ReadTransportSink for HttpReadSink<'_, '_, '_, T> {
    fn begin_phase(
        &mut self,
        phase: &mut oasis7_cas::verified_retention::OrdinaryPhase,
    ) -> io::Result<()> {
        self.output.begin_read_phase(phase)
    }
    fn part(&mut self, bytes: &[u8]) -> io::Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        // IO phase admission and physical source handoff preceded this part.
        // Keep the original header-slot release at the first actual payload.
        drop(self.admission.take());
        if let Some(metadata) = self.metadata.take() {
            *self.started = true;
            write!(
                self.output,
                "HTTP/1.1 200 OK\r\n{}Access-Control-Expose-Headers: X-Oasis7-Blob-Metadata\r\nX-Oasis7-Blob-Metadata: {metadata}\r\nContent-Type: application/octet-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
                self.cors
            )?;
        }
        write!(self.output, "{:x}\r\n", bytes.len())?;
        self.output.write_all(bytes)?;
        self.output.write_all(b"\r\n")
    }
    fn finish(&mut self) -> io::Result<()> {
        drop(self.metadata.take());
        if !*self.started {
            return Err(io::ErrorKind::InvalidData.into());
        }
        finish_output(self.output, |output| output.write_all(b"0\r\n\r\n"))?;
        drop(self.admission.take());
        self.cors.0 = None;
        Ok(())
    }
    fn failed(&mut self, failure: crate::orthogonal_blob::ReadFailure<'_>) {
        if *self.started || !self.output.can_respond() {
            return;
        }
        let status = storage_failure(failure);
        *self.started = true;
        let result = finish_output(self.output, |output| {
            write!(
                output,
                "HTTP/1.1 {status} Rejected\r\n{}Content-Length: 0\r\nConnection: close\r\n{}\r\n",
                self.cors,
                if status == 429 {
                    "Retry-After: 1\r\n"
                } else {
                    ""
                }
            )
        });
        if let Err(error) = result {
            *self.terminal_error = Some(error);
        }
    }
    fn abort(&mut self) {
        self.output.abort_response();
    }
}

#[cfg(test)]
#[path = "orthogonal_blob_gateway_head_tests.rs"]
mod gateway_head_tests;
