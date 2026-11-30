//! Original-operation index in the *same* fenced Fresh/FirstReserve namespace.
//!
//! Dark only: this module neither signs, persists nor serves originals. A real
//! backend must commit the complete current tuple, operation identity, original
//! signed bytes and spend with ONE protected CAS. A second WAL/CAS is forbidden.
//! A local equality check is not an independent protection or time witness.
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::binding::{BftSignerErrorV3, invalid};
use super::state::validate_digest;
use super::{BftFirstReserveSnapshotV1, BftPrivateRetentionAdmissionInputRefV1};

const REQUEST_DOMAIN: &[u8] = b"oasis7.bft.private-retention.original-request.v1\0";
const RECEIPT_DOMAIN: &[u8] = b"oasis7.bft.private-retention.original-receipt.v1\0";
const MAX_ORIGINAL_OPERATIONS: usize = 4096;
const MAX_ORIGINAL_BYTES: usize = 1024 * 1024;
const MAX_ORIGINAL_RETAINED_BYTES: usize = 64 * 1024 * 1024;
const MAX_ORIGINAL_REFS: usize = 16;

/// Hash exact original signed bytes, not a decoded/reencoded receipt. Retain
/// the original byte string beside its digest in the protected transaction.
fn byte_digest(domain: &[u8], original: &[u8]) -> String {
    let mut digest = blake3::Hasher::new();
    digest.update(domain);
    digest.update(&(original.len() as u64).to_be_bytes());
    digest.update(original);
    digest.finalize().to_hex().to_string()
}

/// Original identity and immutable response for an already independently
/// verified operation. This is not a current lease or response authorization.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BftRetainedOriginalOperationV1 {
    pub schema_version: u32,
    pub operation_id: String,
    pub source: super::BftPrivateRetentionSourceV1,
    pub ledger_origin_digest: String,
    pub signed_request_bytes: Vec<u8>,
    pub original_request_digest: String,
    pub before_revision: u64,
    pub before_state_digest: String,
    pub after_revision: u64,
    pub after_state_digest: String,
    pub original_lease_generation: u64,
    pub original_lease_token_digest: String,
    pub input_refs: Vec<BftPrivateRetentionAdmissionInputRefV1>,
    pub signed_receipt_bytes: Vec<u8>,
    pub original_receipt_digest: String,
    pub cumulative_reserved_response_bytes: u64,
}

impl std::fmt::Debug for BftRetainedOriginalOperationV1 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BftRetainedOriginalOperationV1")
            .field("operation_id", &self.operation_id)
            .field("original_request_digest", &self.original_request_digest)
            .field("original_receipt_digest", &self.original_receipt_digest)
            .field("original_request_bytes", &self.signed_request_bytes.len())
            .field("original_receipt_bytes", &self.signed_receipt_bytes.len())
            .finish_non_exhaustive()
    }
}

impl BftRetainedOriginalOperationV1 {
    /// This checks shape/byte identity only. Signature verification, original
    /// H/source authority, charge, Ready and Seal remain independent obligations.
    pub fn validate(&self) -> Result<(), BftSignerErrorV3> {
        if self.schema_version != 1
            || self.operation_id.is_empty()
            || self.operation_id.len() > 128
            || !self
                .operation_id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"_-:".contains(&byte))
            || self.signed_request_bytes.is_empty()
            || self.signed_request_bytes.len() > MAX_ORIGINAL_BYTES
            || self.signed_receipt_bytes.is_empty()
            || self.signed_receipt_bytes.len() > MAX_ORIGINAL_BYTES
            || self.input_refs.is_empty()
            || self.input_refs.len() > MAX_ORIGINAL_REFS
            || self.original_lease_generation == 0
            || self.after_revision < self.before_revision
        {
            return Err(invalid(
                "original operation identity or byte capacity invalid",
            ));
        }
        self.source.validate()?;
        for digest in [
            &self.ledger_origin_digest,
            &self.original_request_digest,
            &self.before_state_digest,
            &self.after_state_digest,
            &self.original_lease_token_digest,
            &self.original_receipt_digest,
        ] {
            validate_digest(digest)?;
        }
        if self.original_request_digest != byte_digest(REQUEST_DOMAIN, &self.signed_request_bytes)
            || self.original_receipt_digest
                != byte_digest(RECEIPT_DOMAIN, &self.signed_receipt_bytes)
        {
            return Err(invalid("original signed byte identity changed"));
        }
        let mut previous: Option<&str> = None;
        for reference in &self.input_refs {
            reference.validate()?;
            if reference.source != self.source
                || reference.key.ledger_origin_digest != self.ledger_origin_digest
                || previous.is_some_and(|before| before >= reference.key.header_id.as_str())
            {
                return Err(invalid(
                    "original operation source/ref order or identity differs",
                ));
            }
            previous = Some(&reference.key.header_id);
        }
        Ok(())
    }

    pub fn request_digest_from_original_bytes(original: &[u8]) -> String {
        byte_digest(REQUEST_DOMAIN, original)
    }

    pub fn receipt_digest_from_original_bytes(original: &[u8]) -> String {
        byte_digest(RECEIPT_DOMAIN, original)
    }
}

/// A single CAS envelope. The existing original Fresh/FirstReserve tuple is
/// never recomputed or rewritten; the operation index extends that same value.
/// The production backend owns a single writer, lease/floor and exact readback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BftOriginalRetentionTxnSnapshotV1 {
    pub current: BftFirstReserveSnapshotV1,
    pub current_retention: Option<super::BftCurrentRetentionV1>,
    pub original_operations: BTreeMap<String, BftRetainedOriginalOperationV1>,
}

impl BftOriginalRetentionTxnSnapshotV1 {
    pub fn validate(&self) -> Result<(), BftSignerErrorV3> {
        self.validate_with_byte_budget(MAX_ORIGINAL_RETAINED_BYTES)
    }

    pub(super) fn validate_with_byte_budget(
        &self,
        maximum_bytes: usize,
    ) -> Result<(), BftSignerErrorV3> {
        if let Some(current) = &self.current_retention {
            if self.current.current.original.is_none() {
                return Err(invalid("Ready Fresh original absent"));
            }
            current.validate_current(&self.current)?;
            let original = self
                .current
                .reservation
                .as_ref()
                .ok_or_else(|| invalid("Ready original absent"))?;
            let reference = original.input.descriptor()?;
            self.check_record("first-reserve", &original.ledger.receipt, &reference)?;
            self.check_record("first-ready", &current.ledger.receipt, &reference)?;
        } else if self
            .current
            .current
            .signer
            .state
            .private_retention
            .as_ref()
            .is_some_and(|head| head.schema_version == 3)
        {
            return Err(invalid("Head3 current retention absent"));
        }
        if self.original_operations.len() > MAX_ORIGINAL_OPERATIONS {
            return Err(invalid("original operation index capacity exceeded"));
        }
        let mut original_bytes = 0_usize;
        for (id, operation) in &self.original_operations {
            operation.validate()?;
            original_bytes = original_bytes
                .checked_add(operation.signed_request_bytes.len())
                .and_then(|total| total.checked_add(operation.signed_receipt_bytes.len()))
                .ok_or_else(|| invalid("original operation index byte overflow"))?;
            if original_bytes > maximum_bytes {
                return Err(invalid("original operation index total byte limit"));
            }
            if id != &operation.operation_id
                || operation.original_lease_generation
                    > self.current.current.signer.lease_generation
                || (operation.source == self.current.current.marker.source
                    && operation.ledger_origin_digest
                        == self.current.current.marker.ledger_origin_digest
                    && operation.after_revision > self.current.current.signer.state.revision)
                || operation.cumulative_reserved_response_bytes
                    > self.current.current.reserved_response_bytes
            {
                return Err(invalid(
                    "protected original operation index differs from current",
                ));
            }
        }
        Ok(())
    }

    /// Prepare the COMPLETE protected retention tuple for one actual Noise
    /// response's externally measured network bytes. No separately persisted
    /// transfer counter or response WAL is permitted. A backend must compare
    /// and commit this exact expected→next envelope in ONE fenced transaction,
    /// then reread it before any original bytes are released to the peer.
    /// A failed or unknown commit is never refunded or automatically retried.
    pub fn prepare_original_response_charge(
        &self,
        lease_generation: u64,
        lease_token_digest: &str,
        exact_outer_bytes: u64,
    ) -> Result<Self, BftSignerErrorV3> {
        self.validate()?;
        let signer = &self.current.current.signer;
        if lease_generation == 0
            || signer.lease_generation != lease_generation
            || signer.lease_token_digest != lease_token_digest
            || exact_outer_bytes == 0
            || exact_outer_bytes > 128 * 1024
        {
            return Err(invalid(
                "original response current lease or encoded size invalid",
            ));
        }
        let head = signer
            .state
            .private_retention
            .as_ref()
            .ok_or_else(|| invalid("original response requires covered retention"))?;
        head.validate_supported_head(&signer.state.binding_digest)?;
        if head.source != self.current.current.marker.source {
            return Err(invalid(
                "original response source differs from protected marker",
            ));
        }
        let total = self
            .current
            .current
            .reserved_response_bytes
            .checked_add(exact_outer_bytes)
            .ok_or_else(|| invalid("original response spend overflow"))?;
        if head
            .retained_material_bytes
            .and_then(|retained| retained.checked_add(total))
            .is_none_or(|bytes| bytes > super::BFT_SUCCESSOR_WINDOW_MAX_ARCHIVE_BYTES_V1)
        {
            return Err(invalid(
                "original response exceeds protected namespace 4 GiB",
            ));
        }
        let mut next = self.clone();
        next.current.current.reserved_response_bytes = total;
        next.validate()?;
        Ok(next)
    }

    /// Historical read identity uses the original request bytes. A newer
    /// current lease does NOT re-sign or replace an older operation result.
    pub fn lookup_original(
        &self,
        operation_id: &str,
        signed_request_bytes: &[u8],
    ) -> Result<Option<&BftRetainedOriginalOperationV1>, BftSignerErrorV3> {
        self.validate()?;
        let Some(stored) = self.original_operations.get(operation_id) else {
            return Ok(None);
        };
        if stored.original_request_digest != byte_digest(REQUEST_DOMAIN, signed_request_bytes)
            || stored.signed_request_bytes != signed_request_bytes
        {
            return Err(invalid(
                "original operation identity reused with different bytes",
            ));
        }
        Ok(Some(stored))
    }

    /// Prepare exactly one new operation under the CURRENT expected lease.
    /// Duplicate original identity may only yield the identical old result;
    /// no second debit, journal or signed receipt is permitted on replay.
    pub fn prepare_single_atomic_operation(
        &self,
        next_current: BftFirstReserveSnapshotV1,
        new_operation: BftRetainedOriginalOperationV1,
    ) -> Result<Self, BftSignerErrorV3> {
        if self.current_retention.is_some()
            && !self
                .original_operations
                .contains_key(&new_operation.operation_id)
        {
            return Err(invalid("legacy operation cannot advance current Ready"));
        }
        self.prepare_complete(next_current, self.current_retention.clone(), new_operation)
    }

    /// One prepared tuple only: no signing, persistence or response release.
    pub fn prepare_first_ready_operation(
        &self,
        binding: &super::BftSignerBindingV3,
        attestor: &super::BftPrivateRetentionAttestorV1,
        next_current: BftFirstReserveSnapshotV1,
        retention: super::BftCurrentRetentionV1,
        new_operation: BftRetainedOriginalOperationV1,
    ) -> Result<Self, BftSignerErrorV3> {
        retention.verify(binding, attestor, &next_current)?;
        if self
            .current_retention
            .as_ref()
            .is_some_and(|old| old != &retention)
            || new_operation.operation_id
                != format!(
                    "first-ready:{}",
                    retention.ledger.receipt.body.operation_digest
                )
        {
            return Err(invalid("first Ready replaces original selection/operation"));
        }
        self.prepare_complete(next_current, Some(retention), new_operation)
    }

    pub(super) fn check_record(
        &self,
        prefix: &str,
        receipt: &super::BftPrivateRetentionReceiptV1,
        reference: &BftPrivateRetentionAdmissionInputRefV1,
    ) -> Result<(), BftSignerErrorV3> {
        let body = &receipt.body;
        let operation = self
            .original_operations
            .get(&format!("{prefix}:{}", body.operation_digest))
            .ok_or_else(|| invalid("current retention original operation absent"))?;
        if operation.signed_receipt_bytes
            != super::crypto::encode_bounded(receipt, MAX_ORIGINAL_BYTES)?
            || operation.input_refs.as_slice() != std::slice::from_ref(reference)
            || operation.source != body.head.source
            || operation.before_revision != body.before_revision
            || operation.before_state_digest != body.before_state_digest
            || operation.after_revision != body.after_revision
            || operation.after_state_digest != body.after_state_digest
            || operation.original_lease_generation != body.original_lease_generation
        {
            return Err(invalid("retention original receipt/record differs"));
        }
        Ok(())
    }

    /// Reserve room for one new original before the inner signature exists.
    /// The prospective raw receipt length is a conservative encoded upper bound.
    pub(super) fn check_new_operation_capacity(
        &self,
        operation_id: &str,
        request_bytes: usize,
        receipt_bytes: usize,
    ) -> Result<(), BftSignerErrorV3> {
        if self.original_operations.contains_key(operation_id)
            || self.original_operations.len() >= MAX_ORIGINAL_OPERATIONS
            || request_bytes == 0
            || receipt_bytes == 0
            || request_bytes > MAX_ORIGINAL_BYTES
            || receipt_bytes > MAX_ORIGINAL_BYTES
        {
            return Err(invalid(
                "new original operation identity or capacity invalid",
            ));
        }
        let remaining = MAX_ORIGINAL_RETAINED_BYTES
            .checked_sub(request_bytes)
            .and_then(|n| n.checked_sub(receipt_bytes))
            .ok_or_else(|| invalid("new original operation byte capacity"))?;
        self.validate_with_byte_budget(remaining)
    }

    fn prepare_complete(
        &self,
        next_current: BftFirstReserveSnapshotV1,
        current_retention: Option<super::BftCurrentRetentionV1>,
        new_operation: BftRetainedOriginalOperationV1,
    ) -> Result<Self, BftSignerErrorV3> {
        self.validate()?;
        new_operation.validate()?;
        if let Some(previous) = self.original_operations.get(&new_operation.operation_id) {
            if previous != &new_operation
                || next_current != self.current
                || current_retention != self.current_retention
            {
                return Err(invalid("original retry attempts to alter protected result"));
            }
            return Ok(self.clone());
        }
        if self.original_operations.len() == MAX_ORIGINAL_OPERATIONS {
            return Err(invalid("original operation index full"));
        }

        let before = &self.current.current.signer;
        let after = &next_current.current.signer;
        if before.lease_generation == 0
            || before.lease_token_digest.is_empty()
            || after.lease_generation != before.lease_generation
            || after.lease_token_digest != before.lease_token_digest
            || after.protected_time_floor_ms < before.protected_time_floor_ms
            || after.state.binding_digest != before.state.binding_digest
            || new_operation.original_lease_generation != before.lease_generation
            || new_operation.original_lease_token_digest != before.lease_token_digest
            || new_operation.before_revision != before.state.revision
            || new_operation.before_state_digest != before.state.state_digest
            || new_operation.after_revision != after.state.revision
            || new_operation.after_state_digest != after.state.state_digest
            || new_operation.source != self.current.current.marker.source
            || new_operation.ledger_origin_digest
                != self.current.current.marker.ledger_origin_digest
            || next_current.current.marker != self.current.current.marker
            || next_current.current.original != self.current.current.original
            || (self.current.reservation.is_some()
                && next_current.reservation != self.current.reservation)
            || next_current.current.reserved_response_bytes
                <= self.current.current.reserved_response_bytes
            || new_operation.cumulative_reserved_response_bytes
                != next_current.current.reserved_response_bytes
        {
            return Err(invalid(
                "original operation whole-tuple CAS transition invalid",
            ));
        }

        let mut next = Self {
            current: next_current,
            current_retention,
            original_operations: self.original_operations.clone(),
        };
        next.original_operations
            .insert(new_operation.operation_id.clone(), new_operation);
        next.validate()?;
        Ok(next)
    }
}
