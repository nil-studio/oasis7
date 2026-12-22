//! Native control requests borrow one admitted connection and the provider's CAS.
use super::*;
use crate::orthogonal_auth::AuthorizedResume;
use crate::orthogonal_blob::BlobError;
use oasis7_cas::verified_retention::VerifiedAssetScope;
use oasis7_client_api::orthogonal_control::MAX_CONTROL_BYTES;
use oasis7_proto::{
    memory_budget::ReservedValue,
    orthogonal_intent::{
        IntentEnvelope, MAX_INTENT_BYTES, SessionAuthorityView, SessionDelegationCert,
        SessionRevocation,
    },
};

// dark: #8602
pub enum NativeControl<'a> {
    Resume(&'a AuthorizedResume<'a>),
    /// Original master-signed authority query.
    Authority(&'a [u8]),
    /// Original session-signed view query and its original delegation certificate.
    View(&'a [u8], &'a [u8]),
    Intent(AuthorizedIntent<'a>),
    /// Original master-signed delegation bytes and this World’s CAS scope.
    Register(&'a [u8], &'a VerifiedAssetScope),
    /// Original master-signed revocation bytes and this World’s CAS scope.
    Revoke(&'a [u8], &'a VerifiedAssetScope),
}

/// Transport authentication only. No spend, durable receipt or execution right.
// dark: #8602
pub struct AuthorizedIntent<'a> {
    original: &'a [u8],
    session: SessionAuthorityView,
    scope: &'a VerifiedAssetScope,
}
impl AuthorizedIntent<'_> {
    // dark: #8602
    pub fn original(&self) -> &[u8] {
        self.original
    }
    // dark: #8602
    pub fn session(&self) -> &SessionAuthorityView {
        &self.session
    }
    // dark: #8602
    pub fn scope(&self) -> &VerifiedAssetScope {
        self.scope
    }
}

pub(super) enum ControlHandler<'a> {
    Resume(&'a mut dyn FnMut(&AuthorizedResume<'_>, &mut [u8]) -> Result<usize>),
    Both(&'a mut dyn FnMut(NativeControl<'_>, &mut [u8]) -> Result<usize>),
}
impl ControlHandler<'_> {
    pub(super) fn resume(self, request: &AuthorizedResume<'_>, body: &mut [u8]) -> Result<usize> {
        match self {
            Self::Resume(sign) => sign(request, body),
            Self::Both(handle) => handle(NativeControl::Resume(request), body),
        }
    }
}

// The fixed L0 binary codecs include the original signatures.
const DELEGATION_BYTES: usize = 208;
const REVOCATION_BYTES: usize = 128;

impl<C: CurrentWorld> BlobDataHttp<'_, C> {
    /// Both TLS carriers supply a verified Host, a configured Origin (if
    /// present), and an exact-body reader that also validates end of request.
    /// A CAS CORS grant never authorizes cross-origin controls.
    pub(super) fn prepare_control(
        &self,
        head: Head,
        fields: read::AuthorityPayloads<'_>,
        origin: Option<&str>,
        handler: ControlHandler<'_>,
        deadline: Instant,
        receive: impl FnOnce(&mut [u8]) -> Result<()>,
    ) -> Result<ReservedValue<Vec<u8>>> {
        if let Some(origin) = origin
            && !origin
                .strip_prefix("https://")
                .is_some_and(|host| head.fields.host_matches(host))
        {
            return Err(403);
        }
        match head.route {
            read::BlobRoute::Intent => {
                self.prepare_intent(head, fields, handler, deadline, receive)
            }
            read::BlobRoute::Register | read::BlobRoute::Revoke => {
                self.prepare_session_write(head, handler, deadline, receive)
            }
            read::BlobRoute::Authority | read::BlobRoute::View | read::BlobRoute::Resume => {
                self.prepare_session_read(head, fields, handler, deadline, receive)
            }
            _ => Err(404),
        }
    }

    fn prepare_session_read(
        &self,
        head: Head,
        fields: read::AuthorityPayloads<'_>,
        handler: ControlHandler<'_>,
        deadline: Instant,
        receive: impl FnOnce(&mut [u8]) -> Result<()>,
    ) -> Result<ReservedValue<Vec<u8>>> {
        if head.route != read::BlobRoute::Resume && matches!(&handler, ControlHandler::Resume(_)) {
            return Err(404);
        }
        if head.method != read::BlobMethod::Get {
            return Err(405);
        }
        if head.fields.has_upload_token()
            || !head.fields.content_length_is_zero_or_missing()
            || (head.route == read::BlobRoute::Authority && head.fields.has_certificate)
        {
            return Err(400);
        }
        receive(&mut [])?;
        if head.route == read::BlobRoute::Resume {
            return self.get.prepare_resume_fields(fields, |resume, body| {
                check_deadline(deadline)?;
                handler.resume(resume, body)
            });
        }
        let ControlHandler::Both(handle) = handler else {
            return Err(404);
        };
        let original = fields.signed_request.ok_or(400_u16)??;
        if original.is_empty() {
            return Err(400);
        }
        let certificate = fields.certificate.transpose()?;
        let request = if head.route == read::BlobRoute::Authority {
            NativeControl::Authority(&original)
        } else {
            let certificate = certificate.as_deref().ok_or(400_u16)?;
            SessionDelegationCert::decode(certificate).map_err(|_| 400_u16)?;
            NativeControl::View(&original, certificate)
        };
        self.get.control_reply(|body| {
            check_deadline(deadline)?;
            handle(request, body)
        })
    }

    fn prepare_session_write(
        &self,
        head: Head,
        handler: ControlHandler<'_>,
        deadline: Instant,
        receive: impl FnOnce(&mut [u8]) -> Result<()>,
    ) -> Result<ReservedValue<Vec<u8>>> {
        let ControlHandler::Both(handle) = handler else {
            return Err(404);
        };
        if head.method != read::BlobMethod::Post {
            return Err(405);
        }
        let length = head.fields.content_length()?;
        let register = head.route == read::BlobRoute::Register;
        if length > MAX_CONTROL_BYTES as u64 {
            return Err(413);
        }
        let width = if register {
            DELEGATION_BYTES
        } else {
            REVOCATION_BYTES
        };
        if length != width as u64
            || head.fields.has_certificate
            || head.fields.has_signed_request
            || head.fields.has_upload_token()
        {
            return Err(400);
        }
        if !head
            .fields
            .matches_content_type(read::NativeContentType::OctetStream)
        {
            return Err(415);
        }
        let mut backing = [0; DELEGATION_BYTES];
        let original = &mut backing[..width];
        receive(original)?;
        // Decode only the wire shape here. The Host checks the original
        // master's signature and decides current authority.
        let scope = self.get.provider.intent_scope();
        let request = if register {
            SessionDelegationCert::decode(original).map_err(|_| 400_u16)?;
            NativeControl::Register(original, scope)
        } else {
            SessionRevocation::decode(original).map_err(|_| 400_u16)?;
            NativeControl::Revoke(original, scope)
        };
        self.get.control_reply(|body| {
            check_deadline(deadline)?;
            handle(request, body)
        })
    }

    fn prepare_intent(
        &self,
        head: Head,
        fields: read::AuthorityPayloads<'_>,
        handler: ControlHandler<'_>,
        deadline: Instant,
        receive: impl FnOnce(&mut [u8]) -> Result<()>,
    ) -> Result<ReservedValue<Vec<u8>>> {
        let ControlHandler::Both(handle) = handler else {
            return Err(404);
        };
        if head.method != read::BlobMethod::Post {
            return Err(405);
        }
        let length = head.fields.content_length()?;
        if length > MAX_INTENT_BYTES as u64 {
            return Err(413);
        }
        if length == 0 || head.fields.has_signed_request || head.fields.has_upload_token() {
            return Err(400);
        }
        if !head
            .fields
            .matches_content_type(read::NativeContentType::OctetStream)
        {
            return Err(415);
        }
        let certificate = fields.certificate.ok_or(400_u16)??;
        SessionDelegationCert::decode(&certificate).map_err(|_| 400_u16)?;
        // Prepay exact wire plus bounded typed CBOR decoding, canonical
        // re-encoding and signature image before reading the body.
        let provider = self.get.provider;
        let _scratch = provider
            .reserve_transport_ordinary(5 * MAX_INTENT_BYTES)
            .map_err(read::storage)?;
        let mut original = Vec::new();
        original
            .try_reserve_exact(length as usize)
            .map_err(|_| 503_u16)?;
        if original.capacity() != length as usize {
            return Err(503);
        }
        original.resize(length as usize, 0);
        receive(&mut original)?;
        let intent = IntentEnvelope::decode(&original).map_err(|_| 400_u16)?;
        let session = self
            .get
            .current
            .with_current(|world| {
                if world.identity() != provider.identity() {
                    return Err(BlobError::Authority("intent world differs".into()));
                }
                world
                    .gameplay_session(&intent, &certificate)
                    .map_err(BlobError::Authority)
            })
            .map_err(read::storage)?;
        drop(intent);
        self.get.control_reply(|body| {
            check_deadline(deadline)?;
            handle(
                NativeControl::Intent(AuthorizedIntent {
                    original: &original,
                    session,
                    scope: provider.intent_scope(),
                }),
                body,
            )
        })
    }
}

fn check_deadline(deadline: Instant) -> Result<()> {
    if Instant::now() >= deadline {
        Err(408)
    } else {
        Ok(())
    }
}
