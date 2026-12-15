//! One optional socket owner for GET, authenticated presign and bounded uploads.
use crate::{
    orthogonal_auth::AuthorizedBlobRead,
    orthogonal_blob::{BlobProvider, CurrentWorld, TransportAdmission, UploadPermit},
    orthogonal_blob_read_http::{self as read, BlobReadHttp, CorsHeaders, Head, Timed},
};
use oasis7_client_api::orthogonal_blob_upload::{
    CHUNK_BYTES, ExpectedStorageReply, MAX_DATA_REPLY, StorageReply, StorageResult, UploadTicket,
    validate_storage_trust,
};
use oasis7_client_api::world_service::SignedServiceResponse;
use std::{
    io::{self, Read, Write},
    net::{Shutdown, TcpStream},
    sync::{Condvar, Mutex},
    time::{Duration, Instant},
};
#[cfg(target_os = "linux")]
#[allow(
    dead_code,
    reason = "dark: #8602 native H2 dispatch precedes production listener"
)]
#[path = "orthogonal_blob_data_h2.rs"]
mod data_h2;
#[cfg(target_os = "linux")]
#[path = "orthogonal_blob_data_socket.rs"]
pub(crate) mod data_socket;
#[cfg(target_os = "linux")]
// dark: #8602
pub use bounded_rustls::server::RingTls13ServerProfile as NativeTlsProfile;
#[cfg(target_os = "linux")]
pub use data_socket::{AdmittedDataSocket, NativeDataListener};

type Result<T> = read::Result<T>;
#[cfg(target_os = "linux")]
#[path = "orthogonal_blob_native_intent.rs"]
mod native_intent;
#[cfg(target_os = "linux")]
use native_intent::ControlHandler;
#[cfg(target_os = "linux")]
// dark: #8602
pub use native_intent::{AuthorizedIntent, NativeControl};
#[cfg(not(target_os = "linux"))]
type ControlHandler<'a> = &'a ();
const HISTORY: usize = 64;
const ACK_BYTES: usize = 64 * 1024;
/// Includes all fixed history metadata; each active IO phase remains <=512KiB.
pub const HTTP_DATA_ADMISSION_BYTES: usize = read::HTTP_ADMISSION_BYTES;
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
    /// Reuse the same eight slots for a deadline-bound native reader.
    #[cfg(target_os = "linux")]
    // dark: #8602
    pub fn prepare_native_resume(
        &self,
        input: &mut impl Read,
        sign: impl FnOnce(
            &crate::orthogonal_auth::AuthorizedResume<'_>,
            &mut [u8],
        ) -> std::result::Result<usize, u16>,
    ) -> std::result::Result<read::NativeResumeReply<'_>, u16> {
        self.get.prepare_native_resume(input, sign)
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn returned_header_peaks(&self) -> [usize; 8] {
        self.get.returned_header_peaks()
    }
    #[cfg(test)]
    pub(crate) fn active_headers(&self) -> usize {
        self.get.active_headers()
    }
    #[cfg(test)]
    pub(crate) fn expire_records_for_test(&self) {
        let past = Instant::now() - Duration::from_millis(1);
        for record in self.records.lock().unwrap().iter_mut() {
            record.until = past;
        }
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
            let mut started = false;
            let mut cors = CorsHeaders::default();
            if let Err(status) = self.get.admit().and_then(|slot| {
                self.serve(
                    &mut output,
                    &mut started,
                    &mut cors,
                    read::H1Slot::Plain(slot),
                    None,
                )
            }) && !started
            {
                write!(
                    output,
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
    #[cfg(target_os = "linux")]
    // dark: #8602 native ALPN dispatch precedes the production listener.
    #[allow(dead_code, reason = "dark: #8602")]
    pub(crate) fn serve_h1_data(
        &self,
        traffic: read::tls13_input::native_owner::SlotTraffic<'_, '_>,
        authority: &str,
    ) -> Result<()> {
        self.serve_h1_with_controls(traffic, authority, None)
    }

    #[cfg(target_os = "linux")]
    fn serve_h1_with_controls(
        &self,
        traffic: read::tls13_input::native_owner::SlotTraffic<'_, '_>,
        authority: &str,
        resume: Option<ControlHandler<'_>>,
    ) -> Result<()> {
        let (mut output, slot) = traffic.into_h1(authority)?;
        let mut started = false;
        let mut cors = CorsHeaders::default();
        if let Err(status) = self.serve(&mut output, &mut started, &mut cors, slot, resume) {
            if started {
                return Err(status);
            }
            write!(output,"HTTP/1.1 {status} Rejected\r\n{cors}Content-Length: 0\r\nConnection: close\r\n{}\r\n",if status==429 {"Retry-After: 1\r\n"} else {""}).map_err(|_|408_u16)?;
        }
        output.close().map_err(|_| 408_u16)
    }

    fn serve<'origin>(
        &'origin self,
        output: &mut impl read::H1Carrier,
        started: &mut bool,
        cors: &mut CorsHeaders<'origin>,
        admission: read::H1Slot<'_>,
        _handler: Option<ControlHandler<'_>>,
    ) -> Result<()> {
        // Lazy expiry also precedes GET/OPTIONS, so stale pending tickets cannot deny a new flow.
        self.cleanup()?;
        let (head, mut authorities) = output.head(admission.slot(), &self.get.origins, cors)?;
        #[cfg(target_os = "linux")]
        if matches!(
            head.route,
            read::BlobRoute::Resume
                | read::BlobRoute::Intent
                | read::BlobRoute::Register
                | read::BlobRoute::Revoke
                | read::BlobRoute::Authority
                | read::BlobRoute::View
        ) {
            let handler = _handler.ok_or(404_u16)?;
            let body = if head.route == read::BlobRoute::Intent {
                self.prepare_intent(output, head, authorities, cors, handler)?
            } else if matches!(
                head.route,
                read::BlobRoute::Register | read::BlobRoute::Revoke
            ) {
                self.prepare_session_write(output, head, cors, handler)?
            } else if matches!(
                head.route,
                read::BlobRoute::Authority | read::BlobRoute::View
            ) {
                self.prepare_session_read(output, head, authorities, cors, handler)?
            } else {
                if head.method != read::BlobMethod::Get {
                    return Err(405);
                }
                if cors.has_origin()
                    || head.fields.has_upload_token()
                    || !head.fields.content_length_is_zero_or_missing()
                {
                    return Err(400);
                }
                output.check_end()?;
                self.get
                    .prepare_resume_fields(authorities, |resume, body| {
                        handler.resume(resume, body)
                    })?
            };
            output.remaining().map_err(|_| 408_u16)?;
            *started = true;
            return read::write_control(output, &body).map_err(|_| 408_u16);
        }
        if !matches!(
            head.route,
            read::BlobRoute::Presign | read::BlobRoute::Upload
        ) {
            let request = read::get_request(head, authorities)?;
            let Some(prepared) = self.get.prepare_read(output, started, cors, request)? else {
                return Ok(());
            };
            return self
                .get
                .serve_read(output, started, cors, prepared, admission);
        }
        if head.method == read::BlobMethod::Options {
            preflight(&head)?;
            let allowed = if head.route == read::BlobRoute::Upload {
                "Content-Type, X-Oasis7-Signed-Request, X-Oasis7-Session-Certificate, X-Oasis7-Upload-Token"
            } else {
                "Content-Type, X-Oasis7-Session-Certificate"
            };
            output.check_end()?;
            *started = true;
            write!(output, "HTTP/1.1 204 No Content\r\n{cors}Access-Control-Allow-Methods: POST\r\nAccess-Control-Allow-Headers: {allowed}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").map_err(|_| 408_u16)?;
            return Ok(());
        }
        if head.method != read::BlobMethod::Post {
            return Err(405);
        }
        let upload = head.route == read::BlobRoute::Upload;
        let length = head.fields.content_length()?;
        let certificate = authorities.certificate.take().ok_or(400_u16)??;
        let signed_request = authorities.signed_request.take();
        drop(authorities);
        oasis7_proto::orthogonal_intent::SessionDelegationCert::decode(&certificate)
            .map_err(|_| 400_u16)?;
        let staged_raw = if upload {
            Some(signed_request.ok_or(400_u16)??)
        } else {
            drop(signed_request);
            if length > 4096 {
                return Err(413);
            }
            if length == 0 || head.fields.has_signed_request || head.fields.has_upload_token() {
                return Err(400);
            }
            None
        };
        let expected_type = if upload {
            read::NativeContentType::OctetStream
        } else {
            read::NativeContentType::Json
        };
        if !head.fields.matches_content_type(expected_type) {
            return Err(415);
        }
        let supplied = if upload {
            Some(head.fields.upload_token()?)
        } else {
            None
        };
        let raw = staged_raw.map_or_else(
            || -> Result<_> {
                let length = length as usize;
                let mut raw = admission.slot().buffer(length)?;
                raw.extend_zeroed(length)?;
                output.read_exact(&mut raw).map_err(|_| 408_u16)?;
                output.check_end()?;
                Ok(raw)
            },
            Ok,
        )?;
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
            #[cfg(target_os = "linux")]
            output.begin_upload(&mut receiver)?;
            drop(admission);
            let total = authority.request().byte_len;
            #[cfg(target_os = "linux")]
            let deadline = *output.deadline_mut();
            let consume = |receiver: &mut crate::orthogonal_blob::BlobUpload<'_>,
                           chunk: &mut [u8]| {
                read_upload_chunks(output, total, chunk, |bytes, siblings| {
                    receiver
                        .push_chunk(self.get.current, bytes, siblings)
                        .map_err(read::storage)
                })
            };
            #[cfg(target_os = "linux")]
            receiver
                .with_funded_receive(
                    || {
                        if Instant::now() >= deadline {
                            return Err(io::ErrorKind::TimedOut.into());
                        }
                        Ok(())
                    },
                    consume,
                )
                .map_err(|error| match error.kind() {
                    io::ErrorKind::TimedOut => 408_u16,
                    io::ErrorKind::WouldBlock => 429_u16,
                    _ => 503_u16,
                })??;
            #[cfg(not(target_os = "linux"))]
            {
                let mut consume = consume;
                let mut chunk = vec![0; CHUNK_BYTES];
                consume(&mut receiver, &mut chunk)?;
            }
            drop(authority);
            output.check_end()?;
            #[cfg(target_os = "linux")]
            receiver
                .finish_transport_with_funded_ack(
                    self.get.current,
                    ACK_BYTES,
                    MAX_DATA_REPLY,
                    |_, tick, body| {
                        output.remaining()?;
                        let signed =
                            self.sign_reply(&expected, tick, StorageResult::Stored(ticket))?;
                        Self::write_funded_reply(output, started, cors, &signed, body)
                    },
                )
                .map_err(read::storage)?;
            #[cfg(not(target_os = "linux"))]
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
            let mut admission = Some(admission);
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
        output: &mut impl read::H1Carrier,
        started: &mut bool,
        cors: &CorsHeaders<'_>,
        expected: &ExpectedStorageReply,
        tick: u64,
        result: StorageResult,
    ) -> io::Result<()> {
        #[cfg(target_os = "linux")]
        {
            use oasis7_transport_storage::{Account, Buffer, Error};

            let provider = self.get.provider;
            let mut scratch = provider
                .reserve_transport_ordinary(ACK_BYTES)
                .map_err(|_| io::ErrorKind::WouldBlock)?;
            output.remaining()?;
            let signed = self.sign_reply(expected, tick, result)?;
            let backing = MAX_DATA_REPLY
                .checked_add(Account::prepaid_control_bytes())
                .ok_or(io::ErrorKind::InvalidData)?;
            let credit = scratch
                .split(backing)
                .map_err(|_| io::ErrorKind::WouldBlock)?;
            let account = provider
                .transport_account(credit)
                .map_err(|_| io::ErrorKind::OutOfMemory)?;
            let mut reply = Buffer::from_account(account);
            reply
                .try_extend_zeroed(MAX_DATA_REPLY, |_, _| output.remaining().map(|_| ()))
                .map_err(|error| match error {
                    Error::Work(error) => error,
                    _ => io::ErrorKind::OutOfMemory.into(),
                })?;
            Self::write_funded_reply(output, started, cors, &signed, reply.as_mut_slice())
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _workspace = self
                .get
                .provider
                .reserve_transport(ACK_BYTES)
                .map_err(|_| io::ErrorKind::WouldBlock)?;
            output.remaining()?;
            let signed = self.sign_reply(expected, tick, result)?;
            let bytes = serde_json::to_vec(&signed).map_err(io::Error::other)?;
            Self::write_reply(output, started, cors, &bytes)
        }
    }

    #[cfg(target_os = "linux")]
    fn write_funded_reply(
        output: &mut impl read::H1Carrier,
        started: &mut bool,
        cors: &CorsHeaders<'_>,
        signed: &SignedServiceResponse<StorageReply>,
        body: &mut [u8],
    ) -> io::Result<()> {
        let mut body = io::Cursor::new(body);
        serde_json::to_writer(&mut body, signed).map_err(io::Error::other)?;
        let len = usize::try_from(body.position()).map_err(io::Error::other)?;
        Self::write_reply(output, started, cors, &body.into_inner()[..len])
    }

    fn sign_reply(
        &self,
        expected: &ExpectedStorageReply,
        tick: u64,
        result: StorageResult,
    ) -> io::Result<SignedServiceResponse<StorageReply>> {
        let secret = zeroize::Zeroizing::new(hex::encode(self.get.signer.to_bytes()));
        expected
            .sign(tick, result, &secret)
            .map_err(io::Error::other)
    }

    fn write_reply(
        output: &mut impl read::H1Carrier,
        started: &mut bool,
        cors: &CorsHeaders<'_>,
        bytes: &[u8],
    ) -> io::Result<()> {
        if bytes.len() > MAX_DATA_REPLY {
            return Err(io::ErrorKind::InvalidData.into());
        }
        output.remaining()?;
        *started = true;
        write!(
            output,
            "HTTP/1.1 200 OK\r\n{cors}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            bytes.len()
        )?;
        output.write_all(bytes)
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
/// Read the signed upload's exact numbered payloads into the caller's I/O buffer.
/// The transport checks its own end-of-stream after the final numbered payload.
pub(crate) fn read_upload_chunks(
    input: &mut impl Read,
    total: u32,
    buffer: &mut [u8],
    mut consume: impl FnMut(&[u8], &[[u8; 32]]) -> Result<()>,
) -> Result<()> {
    let depth = depth(total);
    let total = total as usize;
    if buffer.len() < CHUNK_BYTES.min(total) {
        return Err(503);
    }
    let mut siblings = [[0; 32]; 14];
    for index in 0..total.div_ceil(CHUNK_BYTES) {
        let mut frame = [0; 8];
        input.read_exact(&mut frame).map_err(|_| 408_u16)?;
        let size = CHUNK_BYTES.min(total - index * CHUNK_BYTES);
        if u32::from_le_bytes(frame[..4].try_into().unwrap()) != index as u32
            || u32::from_le_bytes(frame[4..].try_into().unwrap()) != size as u32
        {
            return Err(422);
        }
        for sibling in &mut siblings[..depth] {
            input.read_exact(sibling).map_err(|_| 408_u16)?;
        }
        let bytes = &mut buffer[..size];
        input.read_exact(bytes).map_err(|_| 408_u16)?;
        consume(bytes, &siblings[..depth])?;
    }
    Ok(())
}

pub(crate) fn encoded_length(length: u32) -> u64 {
    u64::from(length)
        + u64::from(length).div_ceil(CHUNK_BYTES as u64) * (8 + 32 * depth(length) as u64)
}

fn preflight(head: &Head) -> Result<()> {
    if !head.fields.content_length_is_zero_or_missing()
        || !head.fields.matches_preflight_method(read::BlobMethod::Post)
    {
        return Err(400);
    }
    let scope = if head.route == read::BlobRoute::Presign {
        read::compact_fields::HeaderList::Presign
    } else {
        read::compact_fields::HeaderList::Upload
    };
    if !head.fields.allows_requested_headers(scope) {
        return Err(400);
    }
    Ok(())
}

#[cfg(test)]
mod upload_body_tests {
    use super::{encoded_length, read_upload_chunks};

    #[test]
    fn uploaded_chunks_consume_exact_authorized_body_and_keep_terminal_bytes() {
        let wire = b"\0\0\0\0\x03\0\0\0abcnext";
        let mut input = wire.as_slice();
        let mut buffer = [0; 3];
        let mut accepted = 0;
        read_upload_chunks(&mut input, 3, &mut buffer, |bytes, siblings| {
            assert_eq!(bytes, b"abc");
            assert!(siblings.is_empty());
            accepted += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(accepted, 1);
        assert_eq!(input, b"next");
        assert_eq!(encoded_length(3), (wire.len() - input.len()) as u64);

        let mut input = wire.as_slice();
        assert_eq!(
            read_upload_chunks(&mut input, 3, &mut buffer[..2], |_, _| unreachable!()),
            Err(503)
        );
        assert_eq!(input, wire);
        let mut wrong_frame = b"\x01\0\0\0\x03\0\0\0abc".as_slice();
        assert_eq!(
            read_upload_chunks(&mut wrong_frame, 3, &mut buffer, |_, _| unreachable!()),
            Err(422)
        );
        assert_eq!(wrong_frame, b"abc");
        let mut truncated = &wire[..10];
        assert_eq!(
            read_upload_chunks(&mut truncated, 3, &mut buffer, |_, _| unreachable!()),
            Err(408)
        );
    }
}

#[cfg(all(test, target_os = "linux"))]
pub(crate) mod stored_ack_probe {
    use super::*;
    use crate::orthogonal_auth::WorldAuthority;
    use ed25519_dalek::SigningKey;
    use oasis7_cas::{BlobStore, LocalCasStore};
    use oasis7_client_api::orthogonal_control::{PRESIGN_PATH, PresignRequest};
    use oasis7_game_client::native_blob_upload::{UploadConfig, UploadSource, upload_blob};
    use oasis7_proto::memory_budget::MemoryBudget;
    use std::net::TcpListener;

    const UPLOAD_PHASE: usize = 512 * 1024;

    pub(crate) struct ProbeFixture<'a, C> {
        pub(crate) provider: &'a BlobProvider,
        pub(crate) current: &'a C,
        pub(crate) budget: &'a MemoryBudget,
        pub(crate) store: &'a LocalCasStore,
    }

    pub(crate) struct SignedUpload<'a> {
        pub(crate) request: PresignRequest,
        pub(crate) raw: &'a [u8],
        pub(crate) presign_wire: &'a [u8],
        pub(crate) data: &'a [u8],
        pub(crate) certificate: &'a [u8],
    }

    struct Observed<'a, C> {
        current: &'a C,
        budget: &'a MemoryBudget,
        reads: Mutex<Vec<usize>>,
        close_before_reply: Mutex<Option<TcpStream>>,
    }

    impl<C: CurrentWorld> CurrentWorld for Observed<'_, C> {
        fn with_current<T>(
            &self,
            read: impl FnOnce(&WorldAuthority<'_>) -> crate::orthogonal_blob::Result<T>,
        ) -> crate::orthogonal_blob::Result<T> {
            let result = self.current.with_current(read);
            let mut reads = self.reads.lock().unwrap();
            reads.push(self.budget.used());
            // The final real authority check follows the terminal lease and
            // reply credit, before any status line or body can be written.
            if reads.len() == 8
                && let Some(peer) = self.close_before_reply.lock().unwrap().take()
            {
                peer.shutdown(Shutdown::Write).unwrap();
            }
            result
        }
    }

    impl<C: CurrentWorld + Sync> Observed<'_, C> {
        fn exchange(
            &self,
            http: &BlobDataHttp<'_, Self>,
            wire: &[u8],
            close_before_reply: bool,
        ) -> Vec<u8> {
            std::thread::scope(|scope| {
                let listener = TcpListener::bind("127.0.0.1:0").unwrap();
                let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
                client
                    .set_read_timeout(Some(Duration::from_secs(4)))
                    .unwrap();
                let (mut peer, _) = listener.accept().unwrap();
                if close_before_reply {
                    *self.close_before_reply.lock().unwrap() = Some(peer.try_clone().unwrap());
                }
                let worker = scope.spawn(move || http.serve_connection(&mut peer));
                client.write_all(wire).unwrap();
                let mut response = Vec::new();
                client.read_to_end(&mut response).unwrap();
                worker.join().unwrap().unwrap();
                response
            })
        }
    }

    fn response_body(response: &[u8]) -> &[u8] {
        assert!(response.starts_with(b"HTTP/1.1 200 "), "{response:?}");
        let start = response.windows(4).position(|v| v == b"\r\n\r\n").unwrap() + 4;
        &response[start..]
    }

    fn resume_with_native_client<C: CurrentWorld + Sync>(
        http: &BlobDataHttp<'_, C>,
        upload: &SignedUpload<'_>,
        world: oasis7_client_api::world_service::WorldIdentity,
        service_key: &str,
    ) {
        struct NoUpload;
        impl Read for NoUpload {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                panic!("a retained original must not upload twice");
            }
        }
        impl UploadSource for NoUpload {
            fn proof(&mut self, _: u32) -> io::Result<Vec<[u8; 32]>> {
                panic!("a retained original must not need its upload proof again");
            }
        }
        let session = SigningKey::from_bytes(&[8; 32]);
        let secret = zeroize::Zeroizing::new(hex::encode(session.to_bytes()));
        let original = oasis7_client_api::world_service::sign_read_request(
            PRESIGN_PATH,
            &upload.request,
            &secret,
        )
        .unwrap();
        assert_eq!(serde_json::to_vec(&original).unwrap(), upload.raw);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let config = UploadConfig {
            endpoint: format!("http://{}", listener.local_addr().unwrap()),
            world,
            service_public_key: service_key.to_owned(),
            timeout: Duration::from_secs(4),
        };
        std::thread::scope(|scope| {
            let worker = scope.spawn(move || {
                let deadline = Instant::now() + Duration::from_secs(4);
                let mut peer = loop {
                    match listener.accept() {
                        Ok((peer, _)) => break peer,
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                            assert!(Instant::now() < deadline, "native presign must connect");
                            std::thread::sleep(Duration::from_millis(1));
                        }
                        Err(error) => panic!("{error}"),
                    }
                };
                drop(listener);
                http.serve_connection(&mut peer).unwrap();
            });
            let receipt = upload_blob(
                &config,
                upload.request.clone(),
                upload.certificate,
                &session,
                NoUpload,
            )
            .unwrap();
            assert_eq!(receipt.reply().result, StorageResult::AlreadyPresent);
            worker.join().unwrap();
        });
    }

    pub(crate) fn check<C: CurrentWorld + Sync>(
        fixture: ProbeFixture<'_, C>,
        upload: SignedUpload<'_>,
        upload_wire: impl FnOnce(&UploadTicket) -> Vec<u8>,
        close_before_reply: bool,
    ) {
        let current = Observed {
            current: fixture.current,
            budget: fixture.budget,
            reads: Mutex::new(Vec::new()),
            close_before_reply: Mutex::new(None),
        };
        let signer = SigningKey::from_bytes(&[31; 32]);
        let service_key = hex::encode(signer.verifying_key().to_bytes());
        let before_http = fixture.budget.used();
        let http = BlobDataHttp::new(
            fixture.provider,
            &current,
            &signer,
            service_key.clone(),
            vec!["https://viewer.example".into()],
            Duration::from_secs(3),
        )
        .unwrap();
        let expect = |ticket| {
            ExpectedStorageReply::new(
                fixture.provider.identity().clone(),
                service_key.clone(),
                upload.raw,
                upload.request.clone(),
                ticket,
            )
            .unwrap()
        };
        // Only the upload starts the paid publication; presign and its retry
        // run through the same unmodified native socket path.
        let presign = expect(None);
        let first = current.exchange(&http, upload.presign_wire, false);
        let StorageResult::Upload(ticket) = presign
            .verify(response_body(&first))
            .unwrap()
            .payload()
            .result
            .clone()
        else {
            panic!("new upload ticket");
        };
        current.reads.lock().unwrap().clear();
        let idle = fixture.budget.used();
        let limit = fixture
            .budget
            .reserve_ordinary(usize::MAX)
            .unwrap_err()
            .admission_limit;
        let pressure = fixture
            .budget
            .reserve_ordinary(limit - idle - UPLOAD_PHASE)
            .unwrap();
        let response = current.exchange(&http, &upload_wire(&ticket), close_before_reply);
        assert_eq!(
            current.reads.lock().unwrap().as_slice(),
            [
                limit - UPLOAD_PHASE,
                limit - UPLOAD_PHASE,
                limit,
                limit,
                limit,
                limit,
                limit,
                limit
            ]
        );
        assert!(current.close_before_reply.lock().unwrap().is_none());
        assert_eq!(fixture.budget.used(), limit - UPLOAD_PHASE);
        drop(pressure);
        assert_eq!(fixture.budget.used(), idle);
        assert_eq!(
            fixture.store.get(&hex::encode(upload.request.cid)).unwrap(),
            upload.data
        );

        if close_before_reply {
            assert!(response.is_empty());
        } else {
            let expected = expect(Some(ticket.clone()));
            let body = response_body(&response);
            assert_eq!(
                expected.verify(body).unwrap().payload().result,
                StorageResult::Stored(ticket.clone())
            );
            let secret = zeroize::Zeroizing::new(hex::encode(signer.to_bytes()));
            let signed = expected
                .sign(2, StorageResult::Stored(ticket), &secret)
                .unwrap();
            assert_eq!(body, serde_json::to_vec(&signed).unwrap());
        }
        if close_before_reply {
            // Drop all HTTP generation/history state, leaving the real CAS and
            // current session authority in the same owner.
            drop(http);
            assert_eq!(fixture.budget.used(), before_http);
            let reopened = BlobDataHttp::new(
                fixture.provider,
                &current,
                &signer,
                service_key.clone(),
                vec!["https://viewer.example".into()],
                Duration::from_secs(3),
            )
            .unwrap();
            resume_with_native_client(
                &reopened,
                &upload,
                fixture.provider.identity().clone(),
                &service_key,
            );
            assert_eq!(fixture.budget.used(), idle);
            drop(reopened);
            assert_eq!(fixture.budget.used(), before_http);
            assert_eq!(
                fixture.store.get(&hex::encode(upload.request.cid)).unwrap(),
                upload.data
            );
        } else {
            let retry = current.exchange(&http, upload.presign_wire, false);
            assert_eq!(
                presign
                    .verify(response_body(&retry))
                    .unwrap()
                    .payload()
                    .result,
                StorageResult::AlreadyPresent
            );
            assert_eq!(fixture.budget.used(), idle);
        }
    }
}
