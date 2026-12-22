//! Bounded Changes from a current-authorized qualified projection.
use super::*;
use oasis7_world_service::{
    formal_result::build_formal_changes_page, wire::FormalAuthenticatedChangesV1,
};

impl FormalLiveService {
    pub(super) fn handle_formal_changes(&self, request: FormalAuthenticatedChangesV1) -> HttpReply {
        let digest = authority::request_digest(CHANGES_PATH, &request);
        let result = (|| {
            request
                .cursor
                .validate()
                .map_err(|e| FormalReadError::RequestRejected(e.to_string()))?;
            if request.schema_version != 1
                || request.max_items == 0
                || request.max_items > 1024
                || request.max_bytes == 0
                || request.max_bytes > 4 * 1024 * 1024
                || request.read.request.min_commit.is_some()
                || request.read.request.fixed_commit.is_some()
            {
                return Err(FormalReadError::RequestRejected(
                    "formal Changes schema/bounds/request binding".into(),
                ));
            }
            let view = self.read_view(&request.read)?;
            let from = request.read.request.formal_anchor.clone().ok_or_else(|| {
                FormalReadError::RequestRejected("formal Changes anchor missing".into())
            })?;
            build_formal_changes_page(
                from,
                request.cursor,
                request.read.request,
                view,
                request.max_items,
                request.max_bytes,
            )
            .map_err(FormalReadError::Integrity)
        })();
        match result {
            Ok(page) => signed_reply_with_digest(200, CHANGES_PATH, digest, &page, &self.signer),
            Err(error) => signed_error_with_digest(
                503,
                CHANGES_PATH,
                digest,
                "formal_changes_unavailable",
                &error.to_string(),
                &self.signer,
            ),
        }
    }

    pub(super) fn handle_changes(&self, body: &[u8]) -> HttpReply {
        if let Ok(request) = parse_strict::<FormalAuthenticatedChangesV1>(body) {
            return self.handle_formal_changes(request);
        }
        let request: SignedReadRequest<ReadWorldChangesRequest> = match parse_strict(body) {
            Ok(request) => request,
            Err(error) => {
                return raw_error(CHANGES_PATH, body, "invalid_request", &error, &self.signer);
            }
        };
        let digest = authority::request_digest(CHANGES_PATH, &request);
        let validation = (|| {
            authority::verify_read_request(CHANGES_PATH, &request)?;
            request
                .request
                .validate()
                .map_err(|error| error.to_string())?;
            if request.request.cursor.commit.world != self.world
                || request.request.cursor.scope_id != "public"
            {
                return Err("formal changes require the configured world and public scope".into());
            }
            Ok::<_, String>(())
        })();
        if let Err(error) = validation {
            return signed_error_with_digest(
                400,
                CHANGES_PATH,
                digest,
                "invalid_changes_request",
                &error,
                &self.signer,
            );
        }
        signed_error_with_digest(
            503,
            CHANGES_PATH,
            digest,
            "formal_business_proof_unavailable",
            "changes require qualified formal business-result proofs",
            &self.signer,
        )
    }
}
