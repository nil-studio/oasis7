//! Storage ticket claim on the original TLS connection and shared HTTP owner.
use super::*;
use crate::orthogonal_blob::BlobError;
use read::tls13_input::native_owner::{
    PaidHeaderSyntax, SlotTraffic,
    h2_headers::{FirstHeaders, data::CompletedBody},
};

enum Body<'io, 'socket> {
    Upload(FirstHeaders<'io, 'socket>),
    Presign(CompletedBody<'io, 'socket>),
}

impl<C: CurrentWorld> BlobDataHttp<'_, C> {
    // dark: #8602
    pub(crate) fn admit_native(&self) -> Result<read::Admission<'_>> {
        self.get.admit()
    }

    /// All failures consume the connection. After publication a failed reply
    /// must be reconciled through a new presign, never by reusing the ticket.
    // dark: #8602
    #[cfg(test)]
    pub(crate) fn serve_h2_data(
        &self,
        traffic: SlotTraffic<'_, '_>,
        syntax: &PaidHeaderSyntax,
        authority: &str,
    ) -> Result<()> {
        self.serve_h2_with_controls(traffic, syntax, authority, None, &[])
    }

    pub(super) fn serve_h2_with_controls(
        &self,
        traffic: SlotTraffic<'_, '_>,
        syntax: &PaidHeaderSyntax,
        authority: &str,
        handler: Option<ControlHandler<'_>>,
        assets: crate::browser::Assets<'_>,
    ) -> Result<()> {
        self.cleanup()?;
        let (headers, staged) = traffic
            .open_http2()
            .and_then(|opening| opening.first_request_head(syntax, authority, &self.get.origins))
            .map_err(transport)?;
        let (_, head, payloads) = staged.request?;
        if let read::BlobRoute::Browser(path) = head.route {
            let asset = match crate::browser::get(assets, path.path(), &head, staged.origin) {
                Ok(asset) => asset,
                Err(status) => return headers.reject_control(status).map_err(transport),
            };
            return headers
                .receive_body(syntax, 0, |_| Err(io::ErrorKind::InvalidData.into()))
                .and_then(|completed| completed.finish_browser(asset))
                .map_err(transport);
        }
        if head.route.is_control() {
            let Some(handler) = handler else {
                return headers.reject_control(404).map_err(transport);
            };
            // Retain the actual carrier across the one-shot receive callback.
            // A framing error consumes it, so no reply may follow a reset.
            let deadline = headers.opening.traffic.deadline();
            let mut pending = Some(headers);
            let mut completed = None;
            let result = self.prepare_control(
                head,
                payloads,
                staged.origin,
                handler,
                deadline,
                |mut dest| {
                    let headers = pending.take().ok_or(503_u16)?;
                    let received = headers
                        .receive_body(syntax, dest.len() as u64, |chunk| dest.write_all(chunk))
                        .map_err(transport)?;
                    if !dest.is_empty() {
                        return Err(400);
                    }
                    completed = Some(received);
                    Ok(())
                },
            );
            return match (result, completed, pending) {
                (Ok(body), Some(reply), None) => reply.finish_control(&body).map_err(transport),
                (Err(status), Some(reply), None) => {
                    reply.headers.reject_control(status).map_err(transport)
                }
                (Err(status), None, Some(headers)) => {
                    headers.reject_control(status).map_err(transport)
                }
                (Err(status), None, None) => Err(status),
                _ => Err(503),
            };
        }
        if head.method == read::BlobMethod::Options {
            let route = head.route;
            match route {
                read::BlobRoute::Read(_) => {
                    read::get_request(head, payloads)?;
                }
                read::BlobRoute::Presign | read::BlobRoute::Upload => preflight(&head)?,
                read::BlobRoute::Browser(_)
                | read::BlobRoute::Other
                | read::BlobRoute::Resume
                | read::BlobRoute::Intent
                | read::BlobRoute::Register
                | read::BlobRoute::Revoke
                | read::BlobRoute::Authority
                | read::BlobRoute::View => {
                    return Err(404);
                }
            }
            return headers
                .receive_body(syntax, 0, |_| Err(io::ErrorKind::InvalidData.into()))
                .and_then(|completed| completed.finish_preflight(staged.origin, route))
                .map_err(transport);
        }
        if matches!(head.route, read::BlobRoute::Read(_)) {
            let request = read::get_request(head, payloads)?;
            let completed = headers
                .receive_body(syntax, 0, |_| Err(io::ErrorKind::InvalidData.into()))
                .map_err(transport)?;
            return self.get.serve_h2_read(request, completed, staged.origin);
        }
        let upload = match head.route {
            read::BlobRoute::Presign => false,
            read::BlobRoute::Upload => true,
            _ => return Err(404),
        };
        if head.method != read::BlobMethod::Post {
            return Err(405);
        }
        let declared = head.fields.h2_declared_length()?;
        let cert = payloads.certificate.ok_or(400_u16)??;
        oasis7_proto::orthogonal_intent::SessionDelegationCert::decode(&cert)
            .map_err(|_| 400_u16)?;
        let mut deadline = headers.opening.traffic.deadline();
        let (raw, token, body) = if upload {
            if !head
                .fields
                .matches_content_type(read::NativeContentType::OctetStream)
            {
                return Err(415);
            }
            let token = head.fields.upload_token()?;
            (
                payloads.signed_request.ok_or(400_u16)??,
                Some(token),
                Body::Upload(headers),
            )
        } else {
            if head.fields.has_signed_request || head.fields.has_upload_token() {
                return Err(400);
            }
            if !head
                .fields
                .matches_content_type(read::NativeContentType::Json)
            {
                return Err(415);
            }
            let length = declared.ok_or(411_u16)?;
            let mut raw = headers.opening.traffic.presign_buffer(length)?;
            let mut target = &mut raw[..];
            let completed = headers
                .receive_body(syntax, length, |chunk| target.write_all(chunk))
                .map_err(transport)?;
            if !target.is_empty() {
                return Err(400);
            }
            (raw, None, Body::Presign(completed))
        };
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
        // Fetch duplex bodies omit Content-Length. Only the signed upload
        // determines the exact DATA budget, including all proof bytes.
        let length = encoded_length(request.byte_len);
        if upload && declared.is_some_and(|value| value != length) {
            return Err(400);
        }
        let key = (
            request.actor_pubkey,
            request.session_epoch,
            request.nonce.get(),
        );
        check(deadline).map_err(transport)?;
        let (mut claim, permit, ticket) =
            self.claim(key, authorized.original_digest(), token, &mut deadline)?;
        let expected = ExpectedStorageReply::new(
            self.get.provider.identity().clone(),
            self.get.key.clone(),
            &raw,
            request.clone(),
            upload.then(|| ticket.clone()),
        )
        .map_err(|_| 503_u16)?;
        drop(raw);
        drop(cert);
        let mut headers = match body {
            Body::Upload(headers) => headers,
            Body::Presign(mut completed) => {
                completed
                    .headers
                    .opening
                    .traffic
                    .restrict_deadline(deadline)
                    .map_err(transport)?;
                let mut reply = Some(completed);
                let mut send = |tick, result| {
                    let body = reply.take().ok_or(io::ErrorKind::InvalidData)?;
                    self.send_presign(body, staged.origin, &expected, tick, result)
                };
                return match self
                    .get
                    .provider
                    .presign_transport(self.get.current, authorized, permit, |_, tick| {
                        send(tick, StorageResult::AlreadyPresent)
                    })
                    .map_err(read::storage)?
                {
                    TransportAdmission::Existing(()) => claim.finish(Phase::Completed),
                    TransportAdmission::Upload(permit, tick) => {
                        claim.publish(*permit)?;
                        send(tick, StorageResult::Upload(ticket)).map_err(transport)?;
                        claim.pending()
                    }
                };
            }
        };
        headers
            .opening
            .traffic
            .restrict_deadline(deadline)
            .map_err(transport)?;
        drop(authorized);
        let mut upload = self
            .get
            .provider
            .start_upload(self.get.current, permit.ok_or(409_u16)?)
            .map_err(read::storage)?;
        // Keep the phase account available through the signed ACK. The
        // consumed connection drops before this guard also on reset or error.
        let _carrier = headers
            .promote_upload(upload.carrier_account().map_err(transport)?)
            .map_err(transport)?;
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
                    completed.finish_json(staged.origin, &buffer.into_inner()[..len])
                },
            )
            .map_err(read::storage)?;
        claim.finish(Phase::Completed)
    }
    fn send_presign(
        &self,
        completed: CompletedBody<'_, '_>,
        origin: Option<&str>,
        expected: &ExpectedStorageReply,
        tick: u64,
        result: StorageResult,
    ) -> io::Result<()> {
        use oasis7_transport_storage::{Account, Buffer};
        let provider = self.get.provider;
        let deadline = completed.headers.opening.traffic.deadline();
        check(deadline)?;
        let mut scratch = provider
            .reserve_transport_ordinary(ACK_BYTES)
            .map_err(|_| io::ErrorKind::WouldBlock)?;
        let credit = scratch
            .split(MAX_DATA_REPLY + Account::prepaid_control_bytes())
            .map_err(|_| io::ErrorKind::WouldBlock)?;
        let account = provider
            .transport_account(credit)
            .map_err(|_| io::ErrorKind::OutOfMemory)?;
        let mut body = Buffer::from_account(account);
        body.try_extend_zeroed(MAX_DATA_REPLY, |_, _| Ok::<_, std::convert::Infallible>(()))
            .map_err(|_| io::ErrorKind::OutOfMemory)?;
        let signed = self.sign_reply(expected, tick, result)?;
        let mut buffer = io::Cursor::new(body.as_mut_slice());
        serde_json::to_writer(&mut buffer, &signed).map_err(io::Error::other)?;
        let len = buffer.position() as usize;
        completed.finish_json(origin, &buffer.into_inner()[..len])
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
