//! First Fresh Ready/OriginalLocal shape and original-receipt verification.
//! Pure preparation grants no material, signing, transport or storage authority.
use super::binding::invalid;
use super::crypto::{digest_hex, encode_bounded, verify_signature};
use super::fresh_coverage::{MAP_DOMAIN, RECEIPT_DOMAIN};
use super::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BftPrivateRetentionSelectionCommitmentV1 {
    pub root: String,
    pub encoded_bytes: u64,
    pub count: u32,
    pub sequence: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum BftPrivateRetentionSelectionOperationV1 {
    ReadyOriginalLocal {
        reference: BftPrivateRetentionAdmissionInputRefV1,
        expected_revision: u64,
        expected_state_digest: String,
        expected_head_digest: String,
    },
}
impl BftPrivateRetentionSelectionOperationV1 {
    pub fn digest(&self) -> Result<String, BftSignerErrorV3> {
        let Self::ReadyOriginalLocal {
            reference,
            expected_state_digest,
            expected_head_digest,
            ..
        } = self;
        reference.validate()?;
        state::validate_digest(expected_state_digest)?;
        state::validate_digest(expected_head_digest)?;
        digest_hex("oasis7.bft.private-retention.original-local-ready.v1", self)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BftPrivateRetentionSelectionKindV1 {
    OriginalLocal,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BftPrivateRetentionSelectionV1 {
    pub source: BftPrivateRetentionSourceV1,
    pub key: BftPrivateRetentionKeyV1,
    pub reference: BftPrivateRetentionAdmissionInputRefV1,
    pub kind: BftPrivateRetentionSelectionKindV1,
    pub local_identity_digest: String,
    pub local_identity_bytes: u64,
    pub sequence: u64,
    pub operation_digest: String,
    pub operation: BftPrivateRetentionSelectionOperationV1,
}
impl BftPrivateRetentionSelectionV1 {
    pub fn digest(&self) -> Result<String, BftSignerErrorV3> {
        digest_hex("oasis7.bft.private-retention.selection.v1", self)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BftPrivateRetentionSelectionIndexV1 {
    pub source: BftPrivateRetentionSourceV1,
    pub last_sequence: u64,
    pub selections: [BftPrivateRetentionSelectionV1; 1],
}
impl BftPrivateRetentionSelectionIndexV1 {
    pub fn commitment(&self) -> Result<BftPrivateRetentionSelectionCommitmentV1, BftSignerErrorV3> {
        Ok(BftPrivateRetentionSelectionCommitmentV1 {
            root: digest_hex("oasis7.bft.private-retention.selection-index.v1", self)?,
            encoded_bytes: encode_bounded(self, 1024 * 1024)?.len() as u64,
            count: 1,
            sequence: self.last_sequence,
        })
    }
}

/// Current Ready state; the first reservation remains a separate immutable value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BftCurrentRetentionV1 {
    pub ledger: BftPrivateRetentionLedgerV1,
    pub selection_index: BftPrivateRetentionSelectionIndexV1,
}
impl BftCurrentRetentionV1 {
    /// Unsigned candidate only. A consumer must independently verify actual
    /// Local material and the complete new price before signing and one CAS.
    pub fn prepare_first(
        original: &BftFirstReservedOriginalV1,
        before: &BftSignerStateV3,
        local_identity_digest: &str,
        local_identity_bytes: u64,
        retained_material_bytes: u64,
        generation: u64,
    ) -> Result<(Self, BftSignerStateV3), BftSignerErrorV3> {
        let old = &original.ledger.receipt.body;
        let reference = original.input.descriptor()?;
        state::validate_digest(local_identity_digest)?;
        if generation < old.original_lease_generation
            || generation == 0
            || before.revision != old.after_revision
            || before.state_digest != old.after_state_digest
            || before.private_retention.as_ref() != Some(&old.head)
            || reference.source != old.head.source
            || !(1..=4 * 1024 * 1024).contains(&local_identity_bytes)
        {
            return Err(invalid(
                "first Ready original predecessor or local identity differs",
            ));
        }
        let operation = BftPrivateRetentionSelectionOperationV1::ReadyOriginalLocal {
            reference: reference.clone(),
            expected_revision: before.revision,
            expected_state_digest: before.state_digest.clone(),
            expected_head_digest: old.head.digest()?,
        };
        let operation_digest = operation.digest()?;
        let selection_index = BftPrivateRetentionSelectionIndexV1 {
            source: reference.source.clone(),
            last_sequence: 1,
            selections: [BftPrivateRetentionSelectionV1 {
                source: reference.source.clone(),
                key: reference.key.clone(),
                reference,
                kind: BftPrivateRetentionSelectionKindV1::OriginalLocal,
                local_identity_digest: local_identity_digest.into(),
                local_identity_bytes,
                sequence: 1,
                operation_digest: operation_digest.clone(),
                operation,
            }],
        };
        let map = original.ledger.map.first_ready()?;
        let bytes = encode_bounded(&map, 1024 * 1024)?;
        let mut head = old.head.clone();
        head.schema_version = 3;
        head.sequence = 3;
        head.selection_commitment = Some(selection_index.commitment()?);
        head.map_digest = digest_hex(MAP_DOMAIN, &map)?;
        head.map_byte_hash = blake3::hash(&bytes).to_hex().to_string();
        head.previous_receipt_digest = Some(digest_hex(
            "oasis7.bft.private-retention.v1.receipt",
            &original.ledger.receipt,
        )?);
        head.retained_material_bytes = Some(retained_material_bytes);
        let after = before.with_first_ready_head(head.clone())?;
        let receipt = BftPrivateRetentionReceiptV1 {
            body: BftPrivateRetentionReceiptBodyV1 {
                head,
                operation_digest,
                original_lease_generation: generation,
                before_revision: before.revision,
                before_state_digest: before.state_digest.clone(),
                after_revision: after.revision,
                after_state_digest: after.state_digest.clone(),
            },
            signature_hex: String::new(),
        };
        Ok((
            Self {
                ledger: BftPrivateRetentionLedgerV1 { map, receipt },
                selection_index,
            },
            after,
        ))
    }

    pub(super) fn validate_current(
        &self,
        snapshot: &BftFirstReserveSnapshotV1,
    ) -> Result<(), BftSignerErrorV3> {
        let original = snapshot
            .reservation
            .as_ref()
            .ok_or_else(|| invalid("Ready lacks original Reserve"))?;
        let current = &snapshot.current.signer;
        // Reconstruct the historical checkpoint without replacing current lease
        // or accepting that reconstruction as independent H authentication.
        let mut before = current.state.clone();
        before.revision = original.ledger.receipt.body.after_revision;
        before.state_digest = original.ledger.receipt.body.after_state_digest.clone();
        before.private_retention = Some(original.ledger.receipt.body.head.clone());
        let choice = &self.selection_index.selections[0];
        let body = &self.ledger.receipt.body;
        let (expected, after) = Self::prepare_first(
            original,
            &before,
            &choice.local_identity_digest,
            choice.local_identity_bytes,
            body.head
                .retained_material_bytes
                .ok_or_else(|| invalid("Ready material bound absent"))?,
            body.original_lease_generation,
        )?;
        if self.selection_index != expected.selection_index
            || self.ledger.map != expected.ledger.map
            || body != &expected.ledger.receipt.body
            || after != current.state
            || body.original_lease_generation > current.lease_generation
        {
            return Err(invalid("current Ready ledger/selection/State differs"));
        }
        fresh_coverage::check_namespace_budget(body, snapshot.current.reserved_response_bytes)
    }

    /// Verify original signatures at their original post-States, then current
    /// Ready independently. Current lease authorization remains the caller's job.
    pub fn verify(
        &self,
        binding: &BftSignerBindingV3,
        attestor: &BftPrivateRetentionAttestorV1,
        snapshot: &BftFirstReserveSnapshotV1,
    ) -> Result<(), BftSignerErrorV3> {
        self.validate_current(snapshot)?;
        let activation = snapshot
            .current
            .original
            .as_ref()
            .ok_or_else(|| invalid("Ready lacks Fresh original"))?;
        let original = snapshot
            .reservation
            .as_ref()
            .ok_or_else(|| invalid("Ready lacks Reserve"))?;
        let generation = snapshot.current.signer.lease_generation;
        let covered = first_reservation::original_activation_state(
            binding,
            attestor,
            &snapshot.current.marker,
            activation,
            generation,
        )?;
        let reference = original.input.descriptor()?;
        let (_, reserved) = first_reservation::reserve_body(
            &covered,
            activation,
            &reference,
            &original.input,
            original.ledger.receipt.body.original_lease_generation,
        )?;
        first_reservation::verify_first_reservation(
            &covered,
            activation,
            &reference,
            original,
            (&reserved, generation),
            attestor,
        )?;
        let state = &snapshot.current.signer.state;
        if state != &reserved.with_first_ready_head(self.ledger.receipt.body.head.clone())? {
            return Err(invalid("Ready current State differs from independent H"));
        }
        state.validate(binding, &attestor.provider_public_key)?;
        verify_signature(
            RECEIPT_DOMAIN,
            &self.ledger.receipt.body,
            &self.ledger.receipt.signature_hex,
            &attestor.provider_public_key,
        )
    }
}

/// Inputs independently authenticated by the future service. Local identity
/// verification and authentication of both wire requests remain its duties.
pub struct BftFirstReadyPreparationInputV1<'a> {
    pub operation: &'a BftPrivateRetentionSelectionOperationV1,
    pub local_identity_digest: &'a str,
    pub local_identity_bytes: u64,
    pub lease_generation: u64,
    pub lease_token_digest: &'a str,
    pub original_request_bytes: &'a [u8],
}

/// Pure, borrowed preparation tied to the exact observed original envelope.
/// No signature, permission, persistence or response is produced here.
pub struct BftFirstReadyPreparationV1<'a> {
    expected: &'a BftOriginalRetentionTxnSnapshotV1,
    binding: &'a BftSignerBindingV3,
    attestor: &'a BftPrivateRetentionAttestorV1,
    next: BftFirstReserveSnapshotV1,
    retention: BftCurrentRetentionV1,
    request: &'a [u8],
    receipt_bound: usize,
}

impl<'a> BftFirstReadyPreparationV1<'a> {
    /// The callback must purely size the complete future reply, including the
    /// checkpoint, full ledger/index, widest cumulative counter, signatures
    /// and framing. Its receipt signature placeholder is for sizing ONLY.
    /// Actual wire authentication and the concrete frame encoder belong to
    /// the service; this type does not authorize a caller to skip them.
    pub fn prepare(
        expected: &'a BftOriginalRetentionTxnSnapshotV1,
        binding: &'a BftSignerBindingV3,
        attestor: &'a BftPrivateRetentionAttestorV1,
        input: BftFirstReadyPreparationInputV1<'a>,
        reply_bound: impl FnOnce(
            &BftSignerStateV3,
            &BftCurrentRetentionV1,
        ) -> Result<u64, BftSignerErrorV3>,
    ) -> Result<Self, BftSignerErrorV3> {
        use fresh_coverage::{ORIGINAL_RECEIPT_RESERVE, check_namespace_budget};

        expected.validate()?;
        let fresh = &expected.current.current;
        let signer = &fresh.signer;
        if expected.current_retention.is_some()
            || signer.lease_generation == 0
            || signer.lease_generation != input.lease_generation
            || signer.lease_token_digest.is_empty()
            || signer.lease_token_digest != input.lease_token_digest
            || !(1..=2048).contains(&input.original_request_bytes.len())
        {
            return Err(invalid(
                "first Ready current lease or original request differs",
            ));
        }
        state::validate_digest(input.lease_token_digest)?;
        let activation = fresh
            .original
            .as_ref()
            .ok_or_else(|| invalid("first Ready lacks original activation"))?;
        let reserve = expected
            .current
            .reservation
            .as_ref()
            .ok_or_else(|| invalid("first Ready lacks original Reserve"))?;
        let reference = reserve.input.descriptor()?;
        expected.check_record("first-reserve", &reserve.ledger.receipt, &reference)?;
        let covered = first_reservation::original_activation_state(
            binding,
            attestor,
            &fresh.marker,
            activation,
            signer.lease_generation,
        )?;
        first_reservation::verify_first_reservation(
            &covered,
            activation,
            &reference,
            reserve,
            (&signer.state, signer.lease_generation),
            attestor,
        )?;
        signer
            .state
            .validate(binding, &attestor.provider_public_key)?;

        // Use a legal widest-size candidate to establish the exact map/index
        // shape. u64::MAX is used ONLY in separate encoded sizing copies,
        // never as a valid typed head, signed body or prepared transaction.
        let (mut sizing, mut widest_state) = BftCurrentRetentionV1::prepare_first(
            reserve,
            &signer.state,
            input.local_identity_digest,
            input.local_identity_bytes,
            BFT_SUCCESSOR_WINDOW_MAX_ARCHIVE_BYTES_V1,
            signer.lease_generation,
        )?;
        if &sizing.selection_index.selections[0].operation != input.operation {
            return Err(invalid(
                "first Ready expected operation or original key differs",
            ));
        }
        let widest_head = &mut sizing.ledger.receipt.body.head;
        widest_head.retained_material_bytes = Some(u64::MAX);
        widest_state.private_retention = Some(widest_head.clone());
        sizing.ledger.receipt.signature_hex = "0".repeat(128);

        let raw = encode_bounded(&sizing.ledger.receipt, ORIGINAL_RECEIPT_RESERVE as usize)?;
        let receipt_bound = raw.len();
        // Vec<u8> can serialize each byte as an integer. Fill the sizing copy
        // with the widest byte value, not the placeholder signature's bytes.
        let record = ready_record(
            &sizing.ledger.receipt,
            &reference,
            input.original_request_bytes,
            input.lease_token_digest,
            u64::MAX,
            vec![u8::MAX; receipt_bound],
        );
        expected.check_new_operation_capacity(
            &record.operation_id,
            input.original_request_bytes.len(),
            receipt_bound,
        )?;
        // The original 16KiB reserve is immutable. This is a NEW separate
        // per-operation charge in the SAME cumulative material counter.
        // Count the receipt, duplicated receipt in record, key and framing.
        encode_bounded(
            &(&sizing.ledger.receipt, &record.operation_id, &record),
            (ORIGINAL_RECEIPT_RESERVE - 256) as usize,
        )?;
        drop(record);
        let map_bytes = encode_bounded(&sizing.ledger.map, 1024 * 1024)?.len() as u64;
        let index_bytes = sizing.selection_index.commitment()?.encoded_bytes;
        let state_bytes = widest_state.encoded_len()? as u64;
        let material = reserve
            .ledger
            .receipt
            .body
            .head
            .retained_material_bytes
            .and_then(|n| n.checked_add(state_bytes.checked_mul(2)?))
            .and_then(|n| n.checked_add(map_bytes))
            .and_then(|n| n.checked_add(index_bytes))
            .and_then(|n| n.checked_add(ORIGINAL_RECEIPT_RESERVE))
            .ok_or_else(|| invalid("first Ready complete metadata capacity"))?;
        // Do not re-charge the original Input or already reserved Local
        // publication/selection material. No previous allocation is refunded.
        let (retention, after) = BftCurrentRetentionV1::prepare_first(
            reserve,
            &signer.state,
            input.local_identity_digest,
            input.local_identity_bytes,
            material,
            signer.lease_generation,
        )?;
        let mut reply_sizing = retention.clone();
        reply_sizing.ledger.receipt.signature_hex = "0".repeat(128);
        let amount = reply_bound(&after, &reply_sizing)?;
        if amount == 0 || amount > crypto::BFT_SIGNER_MAX_FRAME_BYTES_V3 as u64 + 4 {
            return Err(invalid("first Ready full reply bound differs"));
        }
        let mut next = expected.current.clone();
        next.current.signer.state = after;
        next.current.reserved_response_bytes = fresh
            .reserved_response_bytes
            .checked_add(amount)
            .ok_or_else(|| invalid("first Ready response spend overflow"))?;
        check_namespace_budget(
            &retention.ledger.receipt.body,
            next.current.reserved_response_bytes,
        )?;
        Ok(Self {
            expected,
            binding,
            attestor,
            next,
            retention,
            request: input.original_request_bytes,
            receipt_bound,
        })
    }

    /// Only this actual, fully priced body is offered for the inner signature.
    pub fn receipt_body(&self) -> &BftPrivateRetentionReceiptBodyV1 {
        &self.retention.ledger.receipt.body
    }

    /// Consume the preparation with a real provider signature. The existing
    /// complete transaction verifier independently checks the signed receipt
    /// and exact history. The result still requires one backend CAS/readback.
    pub fn finish(
        mut self,
        signature_hex: String,
    ) -> Result<BftOriginalRetentionTxnSnapshotV1, BftSignerErrorV3> {
        self.retention.ledger.receipt.signature_hex = signature_hex;
        let receipt = &self.retention.ledger.receipt;
        let raw = encode_bounded(receipt, self.receipt_bound)?;
        let reference = &self.retention.selection_index.selections[0].reference;
        let record = ready_record(
            receipt,
            reference,
            self.request,
            &self.next.current.signer.lease_token_digest,
            self.next.current.reserved_response_bytes,
            raw,
        );
        encode_bounded(
            &(receipt, &record.operation_id, &record),
            (fresh_coverage::ORIGINAL_RECEIPT_RESERVE - 256) as usize,
        )?;
        self.expected.prepare_first_ready_operation(
            self.binding,
            self.attestor,
            self.next,
            self.retention,
            record,
        )
    }
}

fn ready_record(
    receipt: &BftPrivateRetentionReceiptV1,
    reference: &BftPrivateRetentionAdmissionInputRefV1,
    request: &[u8],
    token: &str,
    spend: u64,
    raw_receipt: Vec<u8>,
) -> BftRetainedOriginalOperationV1 {
    use BftRetainedOriginalOperationV1 as Original;
    let body = &receipt.body;
    Original {
        schema_version: 1,
        operation_id: format!("first-ready:{}", body.operation_digest),
        source: body.head.source.clone(),
        ledger_origin_digest: reference.key.ledger_origin_digest.clone(),
        signed_request_bytes: request.to_vec(),
        original_request_digest: Original::request_digest_from_original_bytes(request),
        before_revision: body.before_revision,
        before_state_digest: body.before_state_digest.clone(),
        after_revision: body.after_revision,
        after_state_digest: body.after_state_digest.clone(),
        original_lease_generation: body.original_lease_generation,
        original_lease_token_digest: token.into(),
        input_refs: vec![reference.clone()],
        original_receipt_digest: Original::receipt_digest_from_original_bytes(&raw_receipt),
        signed_receipt_bytes: raw_receipt,
        cumulative_reserved_response_bytes: spend,
    }
}
