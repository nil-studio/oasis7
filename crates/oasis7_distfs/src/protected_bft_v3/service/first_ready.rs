//! Explicit first Ready/OriginalLocal provider path, not Runtime authority.
use super::super::fresh_coverage::{RECEIPT_DOMAIN, check_namespace_budget};
use super::super::{
    BftCurrentRetentionV1, BftFirstReadyPreparationInputV1, BftFirstReadyPreparationV1,
    BftFirstReservedOriginalV1, BftPrivateRetentionSelectionOperationV1,
};
use super::*;
use std::time::Instant;

/// The independently configured source must verify exact Local material and
/// identity, not trust the requester. Its hold survives commit/readback.
pub trait BftFirstReadyLocalVerifierV1: Send + Sync {
    fn verify_local(
        &self,
        binding: &BftSignerBindingV3,
        original: &BftFirstReservedOriginalV1,
        digest: &str,
        bytes: u64,
        deadline: Instant,
    ) -> Result<Box<dyn Send>, BftSignerErrorV3>;
}

impl BftSignerServiceV3 {
    pub fn with_first_ready(
        mut self,
        verifier: Box<dyn BftFirstReadyLocalVerifierV1>,
    ) -> Result<Self, BftSignerErrorV3> {
        if !self.first_reserve_records_original {
            return Err(invalid("first Ready requires recorded Reserve"));
        }
        self.first_ready = Some(verifier);
        Ok(self)
    }

    pub(super) fn ready_first_original(
        &self,
        runtime: &mut BftSignerServiceRuntimeV3,
        snapshot: BftSignerBackendSnapshotV3,
        request: &SignedBftSignerRequestV3,
        digest: &str,
        raw: &[u8],
    ) -> Result<ReplyDataV3, BftSignerErrorV3> {
        let verifier = self
            .first_ready
            .as_ref()
            .ok_or_else(|| invalid("first Ready unsupported"))?;
        let fresh = self
            .fresh_coverage
            .as_ref()
            .ok_or_else(|| invalid("first Ready lacks Fresh support"))?;
        let (_, timeout) = self
            .first_reserve
            .as_ref()
            .ok_or_else(|| invalid("first Ready lacks Reserve support"))?;
        let deadline = Instant::now()
            .checked_add(*timeout)
            .ok_or_else(|| invalid("first Ready deadline overflow"))?;
        let BftSignerCommandV3::ReadyOriginalLocal {
            operation,
            local_identity_digest,
            local_identity_bytes,
        } = &request.body.command
        else {
            return Err(invalid("first Ready command kind"));
        };
        let generation = snapshot.lease_generation;
        let token = &snapshot.lease_token_digest;
        let expected = runtime
            .backend
            .read_original_operation_envelope_for_lease(generation, token)?;
        expected.validate()?;
        if expected.current.current.signer != snapshot
            || expected.current.current.marker != fresh.marker
        {
            return Err(invalid("first Ready current tuple differs"));
        }
        let reserve = expected
            .current
            .reservation
            .as_ref()
            .ok_or_else(|| invalid("first Ready original Reserve absent"))?;
        let reference = reserve.input.descriptor()?;
        let reserve_body = &reserve.ledger.receipt.body;
        let exact_operation = BftPrivateRetentionSelectionOperationV1::ReadyOriginalLocal {
            reference: reference.clone(),
            expected_revision: reserve_body.after_revision,
            expected_state_digest: reserve_body.after_state_digest.clone(),
            expected_head_digest: reserve_body.head.digest()?,
        };
        if **operation != exact_operation || raw.len() > 2048 {
            return Err(invalid("first Ready original predecessor differs"));
        }
        super::first_reservation::verify_recorded_original(
            &expected,
            reserve,
            &BftSignerCommandV3::ReservePrivateRetentionInput {
                expected_revision: reserve_body.before_revision,
                expected_state_digest: reserve_body.before_state_digest.clone(),
                reference: Box::new(reference),
            },
            &self.binding,
        )?;
        let _hold = verifier.verify_local(
            &self.binding,
            reserve,
            local_identity_digest,
            *local_identity_bytes,
            deadline,
        )?;
        let bound = |state: &BftSignerStateV3, ready: &BftCurrentRetentionV1| {
            let mut signer = snapshot.clone();
            signer.state = state.clone();
            self.retention_reply_bound(
                &signer,
                BftRetentionReplyLedgerV1::Ready(Box::new(ready.clone())),
                request,
                digest,
            )
        };
        let next = if let Some(ready) = &expected.current_retention {
            ready.verify(&self.binding, &fresh.attestor, &expected.current)?;
            let choice = &ready.selection_index.selections[0];
            if choice.operation != **operation
                || choice.local_identity_digest != *local_identity_digest
                || choice.local_identity_bytes != *local_identity_bytes
            {
                return Err(invalid("first Ready cannot replace original selection"));
            }
            let id = format!("first-ready:{}", ready.ledger.receipt.body.operation_digest);
            let stored = expected
                .original_operations
                .get(&id)
                .ok_or_else(|| invalid("first Ready original record absent"))?;
            let original: SignedBftSignerRequestV3 =
                super::super::crypto::decode_bounded(&stored.signed_request_bytes, 2048)?;
            validate_request(&self.binding, &original)?;
            let lease = original
                .body
                .lease
                .as_ref()
                .ok_or_else(|| invalid("first Ready original lease absent"))?;
            if original.body.command != request.body.command
                || lease.generation != stored.original_lease_generation
                || lease_digest(&lease.token)? != stored.original_lease_token_digest
            {
                return Err(invalid(
                    "first Ready original authenticated request differs",
                ));
            }
            let mut next = expected.clone();
            next.current.current.reserved_response_bytes = next
                .current
                .current
                .reserved_response_bytes
                .checked_add(bound(&snapshot.state, ready)?)
                .ok_or_else(|| invalid("first Ready reply spend overflow"))?;
            check_namespace_budget(
                &ready.ledger.receipt.body,
                next.current.current.reserved_response_bytes,
            )?;
            next.validate()?;
            next
        } else {
            let prepared = BftFirstReadyPreparationV1::prepare(
                &expected,
                &self.binding,
                &fresh.attestor,
                BftFirstReadyPreparationInputV1 {
                    operation,
                    local_identity_digest,
                    local_identity_bytes: *local_identity_bytes,
                    lease_generation: generation,
                    lease_token_digest: token,
                    original_request_bytes: raw,
                },
                bound,
            )?;
            live(deadline)?;
            let signature = sign_preimage(
                self.provider_key.as_ref(),
                RECEIPT_DOMAIN,
                prepared.receipt_body(),
            )?;
            prepared.finish(signature)?
        };
        let verified = validate_state(
            &self.binding,
            Some(&fresh.attestor.provider_public_key),
            &next.current.current.signer.state,
        )?;
        live(deadline)?;
        let committed = runtime
            .backend
            .compare_and_commit_original_operation_envelope(&expected, &next)
            .and_then(|()| {
                runtime
                    .backend
                    .read_original_operation_envelope_for_lease(generation, token)
            });
        if !matches!(committed, Ok(ref actual) if actual == &next) {
            runtime.poisoned = true;
            return Err(invalid("first Ready atomic commit/readback uncertain"));
        }
        runtime.verified = Some(verified);
        live(deadline)?;
        let ready = next
            .current_retention
            .ok_or_else(|| invalid("first Ready readback absent"))?;
        self.state_reply(
            next.current.current.signer,
            request,
            digest,
            BftSignerReplyKindV3::PrivateRetention {
                ledger: Box::new(BftRetentionReplyLedgerV1::Ready(Box::new(ready))),
                latest_seal: None,
                reserved_response_bytes: next.current.current.reserved_response_bytes,
            },
        )
    }
}

fn live(deadline: Instant) -> Result<(), BftSignerErrorV3> {
    if Instant::now() >= deadline {
        return Err(invalid("first Ready deadline elapsed"));
    }
    Ok(())
}
