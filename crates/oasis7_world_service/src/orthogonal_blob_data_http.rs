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
type Result<T> = read::Result<T>;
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
            let mut started = false;
            let mut cors = CorsHeaders::default();
            if let Err(status) = self.serve(&mut output, &mut started, &mut cors)
                && !started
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
    fn serve<'origin>(
        &'origin self,
        output: &mut Timed<'_>,
        started: &mut bool,
        cors: &mut CorsHeaders<'origin>,
    ) -> Result<()> {
        // Lazy expiry also precedes GET/OPTIONS, so stale pending tickets cannot deny a new flow.
        let admission = self.get.admit()?;
        self.cleanup()?;
        let (head, mut authorities) =
            read::read_head(output, &self.get.origins, &admission, true)?.parse(cors)?;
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
            read::no_extra(output)?;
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
                let mut raw = admission.buffer(length)?;
                raw.extend_zeroed(length)?;
                output.read_exact(&mut raw).map_err(|_| 408_u16)?;
                read::no_extra(output)?;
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
            &mut output.deadline,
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
            drop(admission);
            let total = authority.request().byte_len;
            let mut chunk = vec![0; CHUNK_BYTES];
            read_upload_chunks(output, total, &mut chunk, |bytes, siblings| {
                receiver
                    .push_chunk(self.get.current, bytes, siblings)
                    .map_err(read::storage)
            })?;
            drop(chunk);
            drop(authority);
            read::no_extra(output)?;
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
                        let mut body = io::Cursor::new(body);
                        serde_json::to_writer(&mut body, &signed).map_err(io::Error::other)?;
                        let len = usize::try_from(body.position()).map_err(io::Error::other)?;
                        Self::write_reply(output, started, cors, &body.into_inner()[..len])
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
        output: &mut Timed<'_>,
        started: &mut bool,
        cors: &CorsHeaders<'_>,
        expected: &ExpectedStorageReply,
        tick: u64,
        result: StorageResult,
    ) -> io::Result<()> {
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
        output: &mut Timed<'_>,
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
