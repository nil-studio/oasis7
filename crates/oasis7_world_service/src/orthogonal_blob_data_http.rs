//! One optional socket owner for GET, authenticated presign and bounded uploads.
use crate::{
    orthogonal_auth::AuthorizedBlobRead,
    orthogonal_blob::{BlobProvider, CurrentWorld, TransportAdmission, UploadPermit},
    orthogonal_blob_read_http::{
        self as read, BlobMethod, BlobReadHttp, BlobRoute, Head, Timed, Transport,
    },
};
use oasis7_client_api::orthogonal_blob_upload::{
    CHUNK_BYTES, ExpectedStorageReply, MAX_DATA_REPLY, StorageResult, UploadTicket,
    validate_storage_trust,
};
use std::{
    io,
    net::{Shutdown, TcpStream},
    sync::{Condvar, Mutex},
    time::{Duration, Instant},
};
type Result<T> = read::Result<T>;
const HISTORY: usize = 64;
const ACK_BYTES: usize = 64 * 1024;
/// Includes all fixed history metadata; each active IO phase remains <=512KiB.
pub const HTTP_DATA_ADMISSION_BYTES: usize = read::HTTP_ADMISSION_BYTES;
struct ReplyBody<'a, T> {
    output: &'a T,
    #[cfg(target_os = "linux")]
    bytes: oasis7_transport_storage::Buffer<u8>,
    #[cfg(not(target_os = "linux"))]
    bytes: Vec<u8>,
}
impl<T: Transport> io::Write for ReplyBody<'_, T> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > MAX_DATA_REPLY - self.bytes.len() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        self.output.remaining()?;
        #[cfg(target_os = "linux")]
        self.bytes
            .try_extend_from_slice(bytes, |_, _| self.output.remaining().map(|_| ()))
            .map_err(reply_storage_error)?;
        #[cfg(not(target_os = "linux"))]
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(target_os = "linux")]
fn reply_storage_error(cause: oasis7_transport_storage::Error<io::Error>) -> io::Error {
    match cause {
        oasis7_transport_storage::Error::Work(error) => error,
        _ => io::ErrorKind::WouldBlock.into(),
    }
}

type Key = ([u8; 32], u32, u64);
enum Phase {
    Pending(UploadPermit),
    Publishing(UploadPermit),
    Working,
    Completed,
    Failed,
}
struct Record {
    key: Key,
    digest: [u8; 32],
    ticket: UploadTicket,
    until: Instant,
    phase: Phase,
}
struct Claim<'a> {
    records: &'a Mutex<Vec<Record>>,
    wake: &'a Condvar,
    key: Key,
    token: [u8; 32],
    complete: bool,
}
impl Claim<'_> {
    fn finish(&mut self, phase: Phase) -> Result<()> {
        let mut records = self.records.lock().map_err(|_| 503_u16)?;
        if let Some(record) = records
            .iter_mut()
            .find(|r| r.key == self.key && r.ticket.token == self.token)
        {
            record.phase = phase;
        }
        self.complete = true;
        self.wake.notify_all();
        Ok(())
    }
    fn publish(&self, permit: UploadPermit) -> Result<()> {
        let mut records = self.records.lock().map_err(|_| 503_u16)?;
        let record = records
            .iter_mut()
            .find(|r| r.key == self.key && r.ticket.token == self.token)
            .ok_or(410_u16)?;
        record.phase = Phase::Publishing(permit);
        Ok(())
    }
    fn pending(&mut self) -> Result<()> {
        let mut records = self.records.lock().map_err(|_| 503_u16)?;
        let record = records
            .iter_mut()
            .find(|r| r.key == self.key && r.ticket.token == self.token)
            .ok_or(410_u16)?;
        let Phase::Publishing(permit) = std::mem::replace(&mut record.phase, Phase::Failed) else {
            return Err(503);
        };
        record.phase = Phase::Pending(permit);
        self.complete = true;
        self.wake.notify_all();
        Ok(())
    }
}
impl Drop for Claim<'_> {
    fn drop(&mut self) {
        if !self.complete {
            let _ = self.finish(Phase::Failed);
        }
    }
}
/// Borrow the canonical World owner; no execution World, listener or permission table is created.
pub struct BlobDataHttp<'a, C> {
    records: Mutex<Vec<Record>>,
    wake: Condvar,
    generation: [u8; 32],
    get: BlobReadHttp<'a, C>,
}
impl<'a, C: CurrentWorld> BlobDataHttp<'a, C> {
    pub fn new(
        provider: &'a BlobProvider,
        current: &'a C,
        signer: &'a ed25519_dalek::SigningKey,
        key: String,
        origins: Vec<String>,
        timeout: Duration,
    ) -> std::result::Result<Self, String> {
        validate_storage_trust(provider.identity(), &key)?;
        let millis = u64::try_from(timeout.as_millis()).map_err(|_| "HTTP timeout")?;
        if millis == 0 || millis > 120000 {
            return Err("HTTP timeout".into());
        }
        let get = BlobReadHttp::new(
            provider,
            current,
            signer,
            key,
            origins,
            Duration::from_millis(millis),
        )?;
        let configuration = std::mem::size_of::<Self>()
            + get.key.capacity()
            + get.origins.capacity() * std::mem::size_of::<String>()
            + get.origins.iter().map(String::capacity).sum::<usize>();
        // The existing startup charge already reserves 16*4096 for bounded IO metadata.
        // History lives in a fixed Vec, never an uncharged growing hash table.
        let metadata = HISTORY * (std::mem::size_of::<Record>() + 64)
            + 16 * (std::mem::size_of::<AuthorizedBlobRead>() + 256);
        if configuration > 8192 || metadata > 16 * 4096 {
            return Err("HTTP metadata budget".into());
        }
        Ok(Self {
            records: Mutex::new(Vec::with_capacity(HISTORY)),
            wake: Condvar::new(),
            generation: random()?,
            get,
        })
    }
    #[cfg(test)]
    pub(crate) fn active_headers(&self) -> usize {
        self.get.active_headers()
    }
    fn cleanup(&self) -> Result<()> {
        self.records.lock().map_err(|_| 503_u16)?.retain(|record| {
            record.until > Instant::now()
                || matches!(record.phase, Phase::Working | Phase::Publishing(_))
        });
        Ok(())
    }
    fn claim(
        &self,
        key: Key,
        digest: [u8; 32],
        supplied: Option<([u8; 32], [u8; 32])>,
        deadline: &mut Instant,
    ) -> Result<(Claim<'_>, Option<UploadPermit>, UploadTicket)> {
        self.cleanup()?;
        let mut records = self.records.lock().map_err(|_| 503_u16)?;
        while records
            .iter()
            .any(|r| r.key == key && matches!(r.phase, Phase::Publishing(_)))
        {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(408);
            }
            records = self
                .wake
                .wait_timeout(records, left)
                .map_err(|_| 503_u16)?
                .0;
        }
        let index = match records.iter().position(|r| r.key == key) {
            Some(index) => index,
            None => {
                if supplied.is_some() {
                    return Err(410);
                }
                if records.len() == HISTORY {
                    return Err(429);
                }
                let ticket = UploadTicket {
                    generation: self.generation,
                    token: random().map_err(|_| 503_u16)?,
                    lifetime_ms: self.get.timeout.as_millis() as u32,
                };
                records.push(Record {
                    key,
                    digest,
                    ticket,
                    until: *deadline,
                    phase: Phase::Failed,
                });
                records.len() - 1
            }
        };
        let record = &mut records[index];
        if record.until <= Instant::now() {
            return Err(410);
        }
        if record.digest != digest {
            return Err(409);
        }
        if let Some((generation, token)) = supplied {
            if generation != self.generation {
                return Err(410);
            }
            if token != record.ticket.token {
                return Err(403);
            }
            if !matches!(record.phase, Phase::Pending(_)) {
                return Err(409);
            }
        } else if matches!(record.phase, Phase::Working) {
            return Err(409);
        }
        *deadline = (*deadline).min(record.until);
        let prior = match std::mem::replace(&mut record.phase, Phase::Working) {
            Phase::Pending(permit) => Some(permit),
            _ => None,
        };
        let ticket = record.ticket.clone();
        Ok((
            Claim {
                records: &self.records,
                wake: &self.wake,
                key,
                token: ticket.token,
                complete: false,
            },
            prior,
            ticket,
        ))
    }
    pub fn serve_connection(&self, socket: &mut TcpStream) -> io::Result<()> {
        let result = (|| {
            socket.set_nonblocking(false)?;
            let mut output = Timed {
                socket,
                deadline: Instant::now() + self.get.timeout,
            };
            self.serve_transport(&mut output)
        })();
        let closed = socket.shutdown(Shutdown::Both);
        result.and(closed)
    }
    /// Shared application carrier; TLS/H2 must supply qualified storage and
    /// terminal delivery themselves. This method does not mint that authority.
    pub(crate) fn serve_transport(&self, output: &mut impl Transport) -> io::Result<()> {
        match self.admit_transport_header() {
            Ok(admission) => self.serve_admitted_transport(output, admission),
            Err(status) => read::finish_output(output, |output| {
                write!(
                    output,
                    "HTTP/1.1 {status} Rejected\r\nContent-Length: 0\r\nConnection: close\r\n{}\r\n",
                    if status == 429 {
                        "Retry-After: 1\r\n"
                    } else {
                        ""
                    }
                )
            }),
        }
    }
    /// This exact guard is acquired before constructing a TLS connection. The
    /// application consumes it without acquiring a second header slot.
    pub(crate) fn admit_transport_header(&self) -> Result<read::Admission<'_>> {
        self.get.admit()
    }
    pub(crate) fn serve_admitted_transport<'s>(
        &'s self,
        output: &mut impl Transport,
        admission: read::Admission<'s>,
    ) -> io::Result<()> {
        if !self.get.owns_admission(&admission) {
            // Destroy any actual carrier roots before retiring the foreign
            // guard. Same parent pool alone never proves this HTTP identity.
            return read::with_transport_cleanup(output, |_| {
                Err(io::ErrorKind::InvalidInput.into())
            });
        }
        let mut started = false;
        let mut response = read::HeaderResponse::new();
        response.scope.admission = Some(admission);
        read::with_transport_cleanup(output, |output| {
            let result = self.serve(
                output,
                &mut started,
                &mut response.cors,
                &mut response.scope,
            );
            if let Some(error) = response.scope.terminal_error.take() {
                return Err(error);
            }
            if let Err(status) = result
                && !started
                && output.can_respond()
            {
                read::finish_output(output, |output| {
                    write!(
                        output,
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
    }
    fn serve<'s>(
        &'s self,
        output: &mut impl Transport,
        started: &mut bool,
        cors: &mut read::Cors<'s>,
        header: &mut read::HeaderScope<'s>,
    ) -> Result<()> {
        // Lazy expiry also precedes GET/OPTIONS, so stale pending tickets cannot deny a new flow.
        // The actual Native or TLS entry already owns this same header guard.
        // No second reservation, count or identity is manufactured here.
        if header.admission.is_none() {
            return Err(503);
        }
        self.cleanup()?;
        let bytes = read::read_head(output, header)?;
        let head = read::parse_borrowed_head(&bytes, &self.get.origins, cors, true)?;
        if !matches!(head.route, BlobRoute::Presign | BlobRoute::Upload) {
            let request = read::get_request(head, header, output)?;
            drop(bytes);
            return self
                .get
                .serve_read(output, started, cors, request, header, true);
        }
        let admission = &mut header.admission;
        if head.method == BlobMethod::Options {
            preflight(&head)?;
            let allowed = if head.route == BlobRoute::Upload {
                "Content-Type, X-Oasis7-Signed-Request, X-Oasis7-Session-Certificate, X-Oasis7-Upload-Token"
            } else {
                "Content-Type, X-Oasis7-Session-Certificate"
            };
            drop(bytes);
            read::no_extra(output)?;
            *started = true;
            read::finish_output(output, |output| write!(output, "HTTP/1.1 204 No Content\r\n{cors}Access-Control-Allow-Methods: POST\r\nAccess-Control-Allow-Headers: {allowed}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")).map_err(|_| 408_u16)?;
            return Ok(());
        }
        if head.method != BlobMethod::Post {
            return Err(405);
        }
        let upload = head.route == BlobRoute::Upload;
        let length = content_length(&head)?;
        let slot = admission.as_ref().ok_or(503_u16)?;
        let certificate = read::decode_header_hex(
            head.fields
                .get("x-oasis7-session-certificate")
                .ok_or(400_u16)?,
            256,
            slot,
            output,
        )?;
        oasis7_proto::orthogonal_intent::SessionDelegationCert::decode(&certificate)
            .map_err(|_| 400_u16)?;
        let raw = if upload {
            Some(read::decode_header_hex(
                head.fields.get("x-oasis7-signed-request").ok_or(400_u16)?,
                4096,
                slot,
                output,
            )?)
        } else {
            if length > 4096 {
                return Err(413);
            }
            if length == 0
                || head.fields.contains_key("x-oasis7-signed-request")
                || head.fields.contains_key("x-oasis7-upload-token")
            {
                return Err(400);
            }
            None
        };
        let expected_type = if upload {
            "application/octet-stream"
        } else {
            "application/json"
        };
        if head
            .fields
            .get("content-type")
            .is_none_or(|value| !value.eq_ignore_ascii_case(expected_type))
        {
            return Err(415);
        }
        let supplied = if upload {
            let value = head.fields.get("x-oasis7-upload-token").ok_or(400_u16)?;
            Some(read::compact_fields::UploadToken::parse(value)?)
        } else {
            None
        };
        drop(bytes);
        let raw = match raw {
            Some(raw) => raw,
            None => {
                let raw = read::read_presign_bytes(length as usize, slot, output)?;
                read::no_extra(output)?;
                raw
            }
        };
        let authority = self
            .get
            .current
            .with_current(|a| {
                a.authorize_blob(&raw, &certificate)
                    .map_err(crate::orthogonal_blob::BlobError::Authority)
            })
            .map_err(read::storage)?;
        output.remaining().map_err(|_| 408_u16)?;
        let request = authority.request();
        if upload && length != encoded_length(request.byte_len) {
            return Err(400);
        }
        let key = (
            request.actor_pubkey,
            request.session_epoch,
            request.nonce.get(),
        );
        let (mut claim, prior, ticket) = self.claim(
            key,
            authority.original_digest(),
            supplied,
            output.deadline_mut(),
        )?;
        let expected = ExpectedStorageReply::new(
            self.get.provider.identity().clone(),
            self.get.key.clone(),
            &raw,
            request.clone(),
            upload.then(|| ticket.clone()),
        )
        .map_err(|_| 503_u16)?;
        drop(raw);
        drop(certificate);
        if upload {
            let permit = prior.ok_or(409_u16)?;
            let mut receiver = self
                .get
                .provider
                .start_upload(self.get.current, permit)
                .map_err(read::storage)?;
            read::with_upload_input(output, |output| {
                receiver
                    .begin_transport_input(|phase| output.begin_upload_input(phase))
                    .map_err(|error| {
                        read::transport_storage_status(oasis7_transport_storage::Error::Work(error))
                    })?;
                let total = authority.request().byte_len;
                let depth = depth(total);
                let chunks = (total as usize).div_ceil(CHUNK_BYTES);
                let capacity = CHUNK_BYTES.min(total as usize);
                #[cfg(target_os = "linux")]
                let mut chunk = receiver
                    .transport_receive_buffer(capacity, || output.remaining().map(|_| ()))
                    .map_err(read::transport_storage_status)?;
                #[cfg(not(target_os = "linux"))]
                let mut chunk = vec![0; capacity];
                drop(admission.take());
                for index in 0..chunks {
                    let mut frame = [0; 8];
                    output.read_exact(&mut frame).map_err(|_| 408_u16)?;
                    let size = CHUNK_BYTES.min(total as usize - index * CHUNK_BYTES);
                    if u32::from_le_bytes(frame[..4].try_into().unwrap()) != index as u32
                        || u32::from_le_bytes(frame[4..].try_into().unwrap()) != size as u32
                    {
                        return Err(422);
                    }
                    let mut siblings = [[0; 32]; 14];
                    for sibling in &mut siblings[..depth] {
                        output.read_exact(sibling).map_err(|_| 408_u16)?;
                    }
                    let payload = &mut chunk.as_mut_slice()[..size];
                    output.read_exact(payload).map_err(|_| 408_u16)?;
                    receiver
                        .push_chunk(self.get.current, payload, &siblings[..depth])
                        .map_err(read::storage)?;
                }
                read::no_extra(output)
            })?;
            drop(authority);
            receiver
                .finish_transport(self.get.current, |_, tick| {
                    self.reply(
                        output,
                        started,
                        cors,
                        &expected,
                        tick,
                        StorageResult::Stored(ticket),
                    )
                })
                .map_err(read::storage)?;
            claim.finish(Phase::Completed)?;
        } else {
            match self
                .get
                .provider
                .presign_transport(self.get.current, authority, prior, |_, tick| {
                    drop(admission.take());
                    self.reply(
                        output,
                        started,
                        cors,
                        &expected,
                        tick,
                        StorageResult::AlreadyPresent,
                    )
                })
                .map_err(read::storage)?
            {
                TransportAdmission::Existing(()) => claim.finish(Phase::Completed)?,
                TransportAdmission::Upload(permit, tick) => {
                    claim.publish(*permit)?;
                    drop(admission.take());
                    self.reply(
                        output,
                        started,
                        cors,
                        &expected,
                        tick,
                        StorageResult::Upload(ticket),
                    )
                    .map_err(|_| 408_u16)?;
                    claim.pending()?;
                }
            }
        }
        Ok(())
    }
    fn reply(
        &self,
        output: &mut impl Transport,
        started: &mut bool,
        cors: &read::Cors<'_>,
        expected: &ExpectedStorageReply,
        tick: u64,
        result: StorageResult,
    ) -> io::Result<()> {
        let workspace = self
            .get
            .provider
            .reserve_transport_ordinary(ACK_BYTES)
            .map_err(|_| io::ErrorKind::WouldBlock)?;
        #[cfg(target_os = "linux")]
        let mut workspace = workspace;
        #[cfg(not(target_os = "linux"))]
        let _workspace = workspace;
        output.remaining()?;
        let secret = zeroize::Zeroizing::new(hex::encode(self.get.signer.to_bytes()));
        let signed = expected
            .sign(tick, result, &secret)
            .map_err(io::Error::other)?;
        #[cfg(target_os = "linux")]
        let bytes = {
            use oasis7_transport_storage::{Account, Buffer};
            let credit = workspace
                .split(MAX_DATA_REPLY + Account::prepaid_control_bytes())
                .map_err(|_| io::ErrorKind::WouldBlock)?;
            let account = self
                .get
                .provider
                .transport_account(credit, |_, _| output.remaining().map(|_| ()))
                .map_err(reply_storage_error)?;
            let mut bytes = Buffer::from_account(account);
            bytes
                .try_reserve_exact(MAX_DATA_REPLY, |_, _| output.remaining().map(|_| ()))
                .map_err(reply_storage_error)?;
            bytes
        };
        #[cfg(not(target_os = "linux"))]
        let bytes = Vec::with_capacity(MAX_DATA_REPLY);
        let mut body = ReplyBody { output, bytes };
        serde_json::to_writer(&mut body, &signed).map_err(|error| {
            if error.io_error_kind() == Some(io::ErrorKind::InvalidData) {
                io::ErrorKind::InvalidData.into()
            } else {
                io::Error::other(error)
            }
        })?;
        let bytes = body.bytes;
        output.remaining()?;
        *started = true;
        read::finish_output(output, |output| {
            write!(
                output,
                "HTTP/1.1 200 OK\r\n{cors}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                bytes.len()
            )?;
            output.write_all(bytes.as_slice())
        })
    }
}
fn random() -> std::result::Result<[u8; 32], String> {
    for _ in 0..8 {
        let mut bytes = [0; 32];
        getrandom::fill(&mut bytes).map_err(|_| "transport randomness")?;
        if bytes != [0; 32] {
            return Ok(bytes);
        }
    }
    Err("transport randomness".into())
}
fn depth(length: u32) -> usize {
    (length as usize)
        .div_ceil(CHUNK_BYTES)
        .next_power_of_two()
        .trailing_zeros() as usize
}
fn encoded_length(length: u32) -> u64 {
    u64::from(length)
        + u64::from(length).div_ceil(CHUNK_BYTES as u64) * (8 + 32 * depth(length) as u64)
}
fn content_length(head: &Head<'_>) -> Result<u64> {
    let raw = head.fields.get("content-length").ok_or(411_u16)?;
    read::compact_fields::ContentLength::parse(raw)
}
fn preflight(head: &Head<'_>) -> Result<()> {
    if head.fields.get("content-length").is_some_and(|v| *v != "0")
        || head.fields.get("access-control-request-method") != Some(&"POST")
    {
        return Err(400);
    }
    if let Some(headers) = head.fields.get("access-control-request-headers") {
        let scope = if head.route == BlobRoute::Presign {
            read::compact_fields::HeaderList::Presign
        } else {
            read::compact_fields::HeaderList::Upload
        };
        if !read::compact_fields::RequestedHeaders::accepts(headers, scope) {
            return Err(400);
        }
    }
    Ok(())
}

#[cfg(all(test, target_os = "linux"))]
mod reply_body_tests {
    use super::*;
    use oasis7_proto::memory_budget::MemoryBudget;
    use oasis7_transport_storage::{Account, Buffer};
    use std::{io::Write, net::TcpListener};

    #[test]
    fn acknowledgment_writer_uses_only_its_paid_backing_and_refuses_overflow() {
        let total = MAX_DATA_REPLY + Account::prepaid_control_bytes();
        let memory = MemoryBudget::new(total, 0).unwrap();
        let work = |_, _| Ok::<(), std::convert::Infallible>(());
        let account = Account::prepaid(&memory, total, work).unwrap();
        let mut bytes = Buffer::from_account(account);
        bytes.try_reserve_exact(MAX_DATA_REPLY, work).unwrap();
        assert!(memory.reserve_ordinary(1).is_err());

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let _client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        let output = Timed {
            socket: &mut peer,
            deadline: Instant::now() + Duration::from_secs(2),
        };
        let mut writer = ReplyBody {
            output: &output,
            bytes,
        };
        writer.write_all(&[b'x'; MAX_DATA_REPLY]).unwrap();
        assert_eq!(
            writer.write(b"x").unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(writer.bytes.as_slice(), &[b'x'; MAX_DATA_REPLY]);
        assert_eq!(memory.used(), total);
        drop(writer);
        assert_eq!(memory.used(), 0);
    }
}
