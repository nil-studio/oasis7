//! Dark Native control reader for authority and session resume queries.
//! It does not own a socket, activate a route, or issue any write authority.

use super::{
    Admission, AuthorityPayloads, BlobMethod, HeaderBytes, Result, head_semantics::HeadScan,
    header_framing::HeaderProgress, read_header_into, storage,
};
use crate::orthogonal_blob::{BlobError, CurrentWorld};
use oasis7_client_api::orthogonal_control::{AuthorityRequest, decode_control};
use std::io::{self, Cursor, Read, Write};

const AUTHORITY_GET: &[u8] = b"GET /v1/sessions/authority HTTP/1.1\r\n";
const AUTHORITY_RESPONSE_BYTES: usize = 8 * 1024;

pub(super) struct AuthorityQuery<'slot, 'pool> {
    original: HeaderBytes<'slot>,
    admission: &'slot Admission<'pool>,
}

pub(super) struct AuthorityReply<'slot> {
    bytes: HeaderBytes<'slot>,
    len: usize,
}

impl AuthorityReply<'_> {
    /// Keep the paid reply live until the one response has been written.
    pub(super) fn write_to(self, output: &mut impl Write) -> io::Result<()> {
        write!(
            output,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            self.len,
        )?;
        output.write_all(&self.bytes[..self.len])
    }
}

/// Frame and preparse one Native authority GET. The caller may now release
/// any inbound record backing before the reply is admitted. Trailing bytes
/// are never treated here as another request; the transport closes the stream.
pub(super) fn read_authority_get<'slot, 'pool>(
    input: &mut impl Read,
    admission: &'slot Admission<'pool>,
) -> Result<AuthorityQuery<'slot, 'pool>> {
    let fields = read_get(input, admission, AUTHORITY_GET)?;
    if fields.certificate.is_some() {
        return Err(400);
    }
    let original = fields.signed_request.ok_or(400_u16)??;
    decode_control::<AuthorityRequest>(&original).map_err(|_| 400_u16)?;
    Ok(AuthorityQuery {
        original,
        admission,
    })
}

const RESUME_GET: &[u8] = b"GET /v1/sessions/resume HTTP/1.1\r\n";

pub(super) struct ResumeQuery<'slot> {
    original: HeaderBytes<'slot>,
    certificate: HeaderBytes<'slot>,
}

impl ResumeQuery<'_> {
    /// Borrow the admitted original through the Host call. The writer still
    /// rechecks current authority and owns the committed receipt window.
    pub(super) fn authorize(
        &self,
        current: &crate::orthogonal_auth::WorldAuthority<'_>,
    ) -> Result<crate::orthogonal_auth::AuthorizedResume<'_>> {
        current
            .authorize_resume_original(&self.original, &self.certificate)
            .map_err(|_| 403)
    }
}

pub(super) fn read_resume_get<'slot>(
    input: &mut impl Read,
    admission: &'slot Admission<'_>,
) -> Result<ResumeQuery<'slot>> {
    resume_fields(read_get(input, admission, RESUME_GET)?)
}

fn resume_fields(fields: AuthorityPayloads<'_>) -> Result<ResumeQuery<'_>> {
    let original = fields.signed_request.ok_or(400_u16)??;
    let certificate = fields.certificate.ok_or(400_u16)??;
    oasis7_proto::orthogonal_intent::SessionDelegationCert::decode(&certificate)
        .map_err(|_| 400_u16)?;
    crate::orthogonal_auth::decode_resume(&original).map_err(|_| 400_u16)?;
    Ok(ResumeQuery {
        original,
        certificate,
    })
}

fn read_get<'slot>(
    input: &mut impl Read,
    admission: &'slot Admission<'_>,
    mut exact_line: &[u8],
) -> Result<AuthorityPayloads<'slot>> {
    let mut scan = HeadScan::new(&[]);
    let mut fields = AuthorityPayloads::default();
    let mut active = None;
    read_header_into(input, |byte| {
        if let Some((&expected, rest)) = exact_line.split_first() {
            if byte != expected {
                return HeaderProgress::InvalidUtf8;
            }
            exact_line = rest;
        }
        scan.feed(&[byte], |_, _, event| {
            fields.observe_control(event, admission, &mut active)
        })
        .1
    })?;
    // The private dark route is bound by the exact line above. The generic
    // scanner still rejects duplicate/invalid framing and non-Native origins.
    let head = scan.finish(true, |_| {})?;
    if !exact_line.is_empty()
        || head.method != BlobMethod::Get
        || !head.fields.has_signed_request
        || !head.fields.content_length_is_zero_or_missing()
        || head.fields.has_upload_token()
    {
        return Err(400);
    }
    Ok(fields)
}

impl<'slot> AuthorityQuery<'slot, '_> {
    /// The original carries its actual admission; the reply must use the same
    /// slot. Borrow existing signing configuration, never the request's key.
    pub(super) fn prepare_reply(
        self,
        current: &impl CurrentWorld,
        service_public_key: &str,
        service_secret: &str,
    ) -> Result<AuthorityReply<'slot>> {
        let AuthorityQuery {
            original,
            admission,
        } = self;
        // For complete admission, reserve the entire reply before borrowing
        // the current World. On refusal we cannot issue any signed proof.
        let mut bytes = admission.buffer(AUTHORITY_RESPONSE_BYTES)?;
        bytes.extend_zeroed(AUTHORITY_RESPONSE_BYTES)?;
        let response = current
            .with_current(|authority| {
                authority
                    .authority_response(&original, service_public_key, service_secret)
                    .map_err(|_| BlobError::Authority("authority query refused".into()))
            })
            .map_err(storage)?;
        drop(original);
        // Encode directly into the prepaid cap. No transport writes occur if
        // the complete signed response cannot be encoded. The snapshot is gone.
        let mut encoded = Cursor::new(&mut *bytes);
        serde_json::to_writer(&mut encoded, &response).map_err(|_| 503_u16)?;
        let len = usize::try_from(encoded.position()).map_err(|_| 503_u16)?;
        Ok(AuthorityReply { bytes, len })
    }
}

/// One response from the trusted Host. Release body credit before the slot.
// dark: #8602
pub struct NativeResumeReply<'a> {
    body: oasis7_proto::memory_budget::ReservedValue<Vec<u8>>,
    _slot: Admission<'a>,
}

impl NativeResumeReply<'_> {
    /// Write once. The transport must close the connection even on partial output.
    // dark: #8602
    pub fn write_to(self, output: &mut impl Write) -> io::Result<()> {
        write_control(output, &self.body)
    }
}

pub(crate) fn write_control(output: &mut impl Write, body: &[u8]) -> io::Result<()> {
    write!(
        output,
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    output.write_all(body)
}

impl<C: CurrentWorld> super::BlobReadHttp<'_, C> {
    /// One Native GET on a deadline-bound reader. The trusted writer must
    /// recheck authority and sign the durable result for this exact original.
    /// No writer or World loan is retained during response I/O.
    // dark: #8602
    pub fn prepare_native_resume(
        &self,
        input: &mut impl Read,
        sign: impl FnOnce(
            &crate::orthogonal_auth::AuthorizedResume<'_>,
            &mut [u8],
        ) -> std::result::Result<usize, u16>,
    ) -> std::result::Result<NativeResumeReply<'_>, u16> {
        let slot = self.admit()?;
        let query = read_resume_get(input, &slot)?;
        let body = self.sign_resume(query, sign)?;
        Ok(NativeResumeReply { body, _slot: slot })
    }

    pub(crate) fn prepare_resume_fields(
        &self,
        fields: AuthorityPayloads<'_>,
        sign: impl FnOnce(&crate::orthogonal_auth::AuthorizedResume<'_>, &mut [u8]) -> Result<usize>,
    ) -> Result<oasis7_proto::memory_budget::ReservedValue<Vec<u8>>> {
        self.sign_resume(resume_fields(fields)?, sign)
    }

    fn sign_resume(
        &self,
        query: ResumeQuery<'_>,
        sign: impl FnOnce(&crate::orthogonal_auth::AuthorizedResume<'_>, &mut [u8]) -> Result<usize>,
    ) -> Result<oasis7_proto::memory_budget::ReservedValue<Vec<u8>>> {
        let authorized = self
            .current
            .with_current(|world| {
                if world.identity() != self.provider.identity() {
                    return Err(BlobError::Authority("resume world differs".into()));
                }
                query
                    .authorize(world)
                    .map_err(|_| BlobError::Authority("resume refused".into()))
            })
            .map_err(storage)?;
        self.control_reply(|body| sign(&authorized, body))
    }

    pub(crate) fn control_reply(
        &self,
        sign: impl FnOnce(&mut [u8]) -> Result<usize>,
    ) -> Result<oasis7_proto::memory_budget::ReservedValue<Vec<u8>>> {
        use oasis7_client_api::orthogonal_response::MAX_RESPONSE_BYTES;
        // Only the provider mints output credit. The Host borrows a
        // fixed slice and cannot substitute a Recovery or foreign lease.
        let credit = self
            .provider
            .reserve_transport_ordinary(MAX_RESPONSE_BYTES)
            .map_err(storage)?;
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(MAX_RESPONSE_BYTES)
            .map_err(|_| 503_u16)?;
        if bytes.capacity() != MAX_RESPONSE_BYTES {
            return Err(503);
        }
        bytes.resize(MAX_RESPONSE_BYTES, 0u8);
        let used = sign(&mut bytes)?;
        if used == 0 || used > MAX_RESPONSE_BYTES {
            return Err(503);
        }
        bytes.truncate(used);
        Ok(credit.downgrade().retain(bytes))
    }
}

#[cfg(test)]
#[path = "orthogonal_authority_read_http_tests.rs"]
mod tests;
