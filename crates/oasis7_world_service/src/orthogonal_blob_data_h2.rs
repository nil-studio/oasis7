//! Storage ticket claim on the original TLS connection and shared HTTP owner.
use super::*;
use crate::orthogonal_blob::BlobError;
use read::tls13_input::native_owner::{
    PaidHeaderSyntax, SlotTraffic, h2_headers::data::CompletedBody,
};

impl<C: CurrentWorld> BlobDataHttp<'_, C> {
    // dark: #8602
    pub(crate) fn admit_native(&self) -> Result<read::Admission<'_>> {
        self.get.admit()
    }

    /// All failures consume the connection. After publication a failed reply
    /// must be reconciled through a new presign, never by reusing the ticket.
    // dark: #8602
    pub(crate) fn serve_h2_upload<'io, 'socket>(
        &self,
        traffic: SlotTraffic<'io, 'socket>,
        syntax: &PaidHeaderSyntax,
        authority: &str,
        reply: impl FnOnce(CompletedBody<'io, 'socket>, Option<&str>, &[u8]) -> io::Result<()>,
    ) -> Result<()> {
        self.cleanup()?;
        let (mut headers, staged) = traffic
            .open_http2()
            .and_then(|opening| opening.first_request_head(syntax, authority, &self.get.origins))
            .map_err(transport)?;
        let (_, head, payloads) = staged.request?;
        if head.route != read::BlobRoute::Upload {
            return Err(404);
        }
        if head.method != read::BlobMethod::Post {
            return Err(405);
        }
        if !head
            .fields
            .matches_content_type(read::NativeContentType::OctetStream)
        {
            return Err(415);
        }
        let length = head.fields.content_length()?;
        let token = head.fields.upload_token()?;
        let cert = payloads.certificate.ok_or(400_u16)??;
        let raw = payloads.signed_request.ok_or(400_u16)??;
        oasis7_proto::orthogonal_intent::SessionDelegationCert::decode(&cert)
            .map_err(|_| 400_u16)?;
        let authorized = self
            .get
            .current
            .with_current(|world| {
                world
                    .authorize_blob(&raw, &cert)
                    .map_err(BlobError::Authority)
            })
            .map_err(read::storage)?;
        let request = authorized.request();
        if encoded_length(request.byte_len) != length {
            return Err(400);
        }
        let key = (
            request.actor_pubkey,
            request.session_epoch,
            request.nonce.get(),
        );
        let mut deadline = headers.opening.traffic.deadline();
        check(deadline).map_err(transport)?;
        let (mut claim, permit, ticket) = self.claim(
            key,
            authorized.original_digest(),
            Some(token),
            &mut deadline,
        )?;
        headers
            .opening
            .traffic
            .restrict_deadline(deadline)
            .map_err(transport)?;
        let expected = ExpectedStorageReply::new(
            self.get.provider.identity().clone(),
            self.get.key.clone(),
            &raw,
            request.clone(),
            Some(ticket.clone()),
        )
        .map_err(|_| 503_u16)?;
        drop(raw);
        drop(cert);
        drop(authorized);
        let upload = self
            .get
            .provider
            .start_upload(self.get.current, permit.ok_or(409_u16)?)
            .map_err(read::storage)?;
        let (upload, completed) = upload
            .stage_h2(self.get.current, headers, syntax, length, || {
                check(deadline)
            })
            .map_err(transport)?;
        upload
            .finish_transport_with_funded_ack(
                self.get.current,
                ACK_BYTES,
                MAX_DATA_REPLY,
                |_, tick, backing| {
                    check(deadline)?;
                    let signed = self.sign_reply(&expected, tick, StorageResult::Stored(ticket))?;
                    let mut buffer = io::Cursor::new(backing);
                    serde_json::to_writer(&mut buffer, &signed).map_err(io::Error::other)?;
                    let len = buffer.position() as usize;
                    reply(completed, staged.origin, &buffer.into_inner()[..len])
                },
            )
            .map_err(read::storage)?;
        claim.finish(Phase::Completed)
    }
}

fn check(deadline: Instant) -> io::Result<()> {
    if Instant::now() >= deadline {
        return Err(io::ErrorKind::TimedOut.into());
    }
    Ok(())
}
fn transport(error: io::Error) -> u16 {
    match error.kind() {
        io::ErrorKind::TimedOut => 408,
        io::ErrorKind::WouldBlock => 429,
        io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof => 400,
        _ => 503,
    }
}
