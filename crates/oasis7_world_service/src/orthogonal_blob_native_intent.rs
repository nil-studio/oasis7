//! Native control requests borrow one admitted connection and the provider's CAS.
use super::*;
use crate::orthogonal_auth::AuthorizedResume;
use crate::orthogonal_blob::BlobError;
use oasis7_cas::verified_retention::VerifiedAssetScope;
use oasis7_proto::{
    memory_budget::ReservedValue,
    orthogonal_intent::{IntentEnvelope, MAX_INTENT_BYTES, SessionDelegationCert},
};
use oasis7_runtime::stage_s1::host_contract::SessionAuthorityView;

// dark: #8602
pub enum NativeControl<'a> {
    Resume(&'a AuthorizedResume<'a>),
    Intent(AuthorizedIntent<'a>),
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

impl<C: CurrentWorld> BlobDataHttp<'_, C> {
    pub(super) fn prepare_intent(
        &self,
        input: &mut impl read::H1Carrier,
        head: Head,
        fields: read::AuthorityPayloads<'_>,
        cors: &CorsHeaders<'_>,
        handler: ControlHandler<'_>,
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
        if length == 0
            || cors.has_origin()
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
        input.read_exact(&mut original).map_err(|_| 408_u16)?;
        input.check_end()?;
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
            input.remaining().map_err(|_| 408_u16)?;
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
