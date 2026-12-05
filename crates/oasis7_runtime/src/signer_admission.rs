//! Admission for the existing receipt-signing implementation, not a new wire.
use super::*;
use oasis7_proto::memory_budget::{MemoryClass, MemoryLimitExceeded, MemoryReservation};
use oasis7_world_state::control_page_cbor::{ControlPageContext, ControlPageError};
use std::mem::size_of;

#[derive(Debug)]
enum Failure {
    Invalid,
    Memory(MemoryLimitExceeded),
    Control(ControlPageError),
    World(WorldError),
}
impl From<MemoryLimitExceeded> for Failure {
    fn from(e: MemoryLimitExceeded) -> Self {
        Self::Memory(e)
    }
}
impl From<ControlPageError> for Failure {
    fn from(e: ControlPageError) -> Self {
        Self::Control(e)
    }
}
impl From<WorldError> for Failure {
    fn from(e: WorldError) -> Self {
        Self::World(e)
    }
}
#[derive(Debug)]
pub(crate) struct ReceiptAdmissionError {
    failure: Failure,
    _fee: Option<MemoryReservation>,
}
impl std::fmt::Display for ReceiptAdmissionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.failure {
            Failure::Invalid => f.write_str("receipt admission overflow"),
            Failure::Memory(e) => std::fmt::Display::fmt(e, f),
            Failure::Control(e) => std::fmt::Display::fmt(e, f),
            Failure::World(e) => write!(f, "{e:?}"),
        }
    }
}
type Result<T> = std::result::Result<T, Failure>;
fn add(a: usize, b: usize) -> Result<usize> {
    a.checked_add(b).ok_or(Failure::Invalid)
}
fn mul(a: usize, b: usize) -> Result<usize> {
    a.checked_mul(b).ok_or(Failure::Invalid)
}

struct Count<'a, 'io, C> {
    ctx: &'a mut ControlPageContext<'io, C>,
    bytes: usize,
    failure: Option<ControlPageError>,
}
impl<C: FnMut() -> bool> std::io::Write for Count<'_, '_, C> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.failure.is_some() {
            return Err(std::io::ErrorKind::Other.into());
        }
        for bytes in bytes.chunks(8192) {
            if let Err(e) = self.ctx.charge_work(1, bytes.len() as u64) {
                self.failure = Some(e);
                return Err(std::io::ErrorKind::Other.into());
            }
            self.bytes = self
                .bytes
                .checked_add(bytes.len())
                .ok_or(std::io::ErrorKind::Other)?;
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
fn measure<C: FnMut() -> bool>(
    receipt: &EffectReceipt,
    height: u64,
    root: &str,
    node: Option<&str>,
    threshold: Option<u16>,
    participants: &[String],
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<usize> {
    let mut count = Count {
        ctx,
        bytes: 0,
        failure: None,
    };
    let result = write_receipt_signing_payload(
        receipt,
        height,
        root,
        node,
        threshold,
        participants,
        &mut count,
    );
    if let Some(e) = count.failure {
        return Err(e.into());
    }
    result?;
    // The second identical serialization and cryptographic message traversal
    // are charged before the real sign/verify call, not after it.
    count
        .ctx
        .charge_work(1 + (count.bytes as u64).div_ceil(64), count.bytes as u64)?;
    Ok(count.bytes)
}
impl ReceiptSigner {
    /// Retain this charge through sign/verify and, when signing, with the actual
    /// returned signature until it is destroyed or moved into its paid event.
    pub(crate) fn admit_receipt_operation<C: FnMut() -> bool>(
        &self,
        receipt: &EffectReceipt,
        height: u64,
        root: &str,
        trusted_signers: &BTreeMap<String, String>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> std::result::Result<MemoryReservation, ReceiptAdmissionError> {
        let bare = |failure| ReceiptAdmissionError {
            failure,
            _fee: None,
        };
        ctx.qualify_owned_control_allocations()
            .map_err(|e| bare(Failure::Control(e)))?;
        // ErrorImpl in pinned serde_json is code(discriminant + max Box<str>/IO
        // payload) + line/column. Its bounded IO formatter and WorldError enum
        // are paid alongside the only unbounded shape-error child: intent_id.
        let bytes = receipt
            .intent_id
            .len()
            .checked_add(size_of::<WorldError>())
            .and_then(|n| n.checked_add(5 * size_of::<usize>() + 128))
            .ok_or_else(|| bare(Failure::Invalid))?;
        let mut error_fee = ctx
            .memory_budget()
            .reserve(bytes, MemoryClass::Ordinary)
            .map_err(|e| bare(Failure::Memory(e)))?;
        match self.admit_receipt_operation_inner(receipt, height, root, trusted_signers, ctx) {
            Ok(mut fee) => {
                fee.merge(&mut error_fee)
                    .map_err(|_| bare(Failure::Invalid))?;
                Ok(fee)
            }
            Err(failure) => Err(ReceiptAdmissionError {
                failure,
                _fee: Some(error_fee),
            }),
        }
    }
    fn admit_receipt_operation_inner<C: FnMut() -> bool>(
        &self,
        receipt: &EffectReceipt,
        height: u64,
        root: &str,
        trusted_signers: &BTreeMap<String, String>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<MemoryReservation> {
        ctx.qualify_owned_control_allocations()?;
        let (n, name_bytes) = match &self.mode {
            ReceiptSignerMode::ThresholdEd25519 {
                threshold,
                signer_keys,
            } => {
                let mut bytes = 0;
                comparisons(ctx, signer_keys.len(), 0)?;
                for name in signer_keys.keys().take(usize::from(*threshold)) {
                    comparisons(ctx, signer_keys.len(), name.len())?;
                    ctx.charge_work(1, name.len() as u64)?;
                    bytes = add(bytes, name.len())?;
                }
                (usize::from(*threshold).min(signer_keys.len()), bytes)
            }
            _ => (0, 0),
        };
        // Borrowed private mode facts, never a caller's claimed heap estimate.
        let _names_fee = ctx.memory_budget().reserve(
            add(mul(n, size_of::<String>())?, name_bytes)?,
            MemoryClass::Ordinary,
        )?;
        let participants: Vec<String> = match &self.mode {
            ReceiptSignerMode::ThresholdEd25519 {
                threshold,
                signer_keys,
            } => signer_keys
                .keys()
                .take(usize::from(*threshold))
                .cloned()
                .collect(),
            _ => Vec::new(),
        };
        let mut payload = 0;
        let mut bytes = size_of::<ReceiptSignature>();
        match &self.mode {
            ReceiptSignerMode::HmacSha256 { key } => {
                ctx.charge_work(1 + (key.len() as u64).div_ceil(64), key.len() as u64)?;
                payload = measure(receipt, height, root, None, None, &[], ctx)?;
                bytes = add(bytes, add(64, root.len())?)?;
            }
            ReceiptSignerMode::Ed25519 { signer_node_id, .. } => {
                payload = measure(receipt, height, root, Some(signer_node_id), None, &[], ctx)?;
                bytes = add(
                    bytes,
                    add(
                        signer_node_id.len(),
                        add(RECEIPT_SIG_ED25519_PREFIX.len() + 128, root.len())?,
                    )?,
                )?;
            }
            ReceiptSignerMode::ThresholdEd25519 { threshold, .. } => {
                for name in &participants {
                    payload = payload.max(measure(
                        receipt,
                        height,
                        root,
                        Some(name),
                        Some(*threshold),
                        &participants,
                        ctx,
                    )?);
                }
                // Actual output: two copies of each selected node name, both
                // output Vecs, signature text, root, and the commitment string.
                bytes = add(
                    bytes,
                    mul(
                        n,
                        size_of::<String>() + size_of::<ReceiptParticipantSignature>(),
                    )?,
                )?;
                bytes = add(bytes, mul(name_bytes, 2)?)?;
                bytes = add(bytes, mul(n, RECEIPT_SIG_ED25519_PREFIX.len() + 128)?)?;
                bytes = add(
                    bytes,
                    RECEIPT_SIG_THRESHOLD_ED25519_PREFIX.len() + 64 + root.len(),
                )?;
                // Commitment sort refs + sort scratch, exact joined preimage.
                bytes = add(
                    bytes,
                    mul(n, 2 * size_of::<&ReceiptParticipantSignature>())?,
                )?;
                bytes = add(
                    bytes,
                    add(name_bytes, mul(n, RECEIPT_SIG_ED25519_PREFIX.len() + 130)?)?,
                )?;
            }
        }
        if let Some(signature) = &receipt.signature {
            let invalid = || WorldError::ReceiptSignatureInvalid {
                intent_id: receipt.intent_id.clone(),
            };
            if signature.algorithm != self.algorithm() {
                return Err(invalid().into());
            }
            let n = signature
                .participants
                .len()
                .max(signature.participant_signatures.len());
            let trees = mul(ctx.event_signature_map_allocation_bytes(n)?, 2)?;
            let scratch = mul(
                signature.participant_signatures.len(),
                2 * size_of::<&ReceiptParticipantSignature>(),
            )?;
            let _proof_phase = ctx
                .memory_budget()
                .reserve(add(trees, scratch)?, MemoryClass::Ordinary)?;
            bytes = add(bytes, add(trees, scratch)?)?;
            let mut members = BTreeSet::new();
            for name in &signature.participants {
                comparisons(ctx, n, name.len())?;
                ctx.charge_work(1, name.len() as u64)?;
                members.insert(name.as_str());
                bytes = add(bytes, mul(name.len(), 2)?)?;
            }
            let mut verified = BTreeSet::new();
            if signature.algorithm == SignatureAlgorithm::Ed25519 {
                let node = signature.signer_node_id.as_deref().ok_or_else(invalid)?;
                comparisons(ctx, trusted_signers.len(), node.len())?;
                preflight_hex(receipt, node, &signature.signature_hex, trusted_signers)?;
                payload = payload.max(measure(receipt, height, root, Some(node), None, &[], ctx)?);
            }
            let mut joined = 0usize;
            for item in &signature.participant_signatures {
                ctx.charge_work(
                    1,
                    add(item.signer_node_id.len(), item.signature_hex.len())? as u64,
                )?;
                comparisons(ctx, n, item.signer_node_id.len())?;
                let member = members.contains(item.signer_node_id.as_str());
                comparisons(ctx, n, item.signer_node_id.len())?;
                let first = member && verified.insert(item.signer_node_id.as_str());
                if signature.algorithm == SignatureAlgorithm::ThresholdEd25519 && first {
                    comparisons(ctx, trusted_signers.len(), item.signer_node_id.len())?;
                    preflight_hex(
                        receipt,
                        &item.signer_node_id,
                        &item.signature_hex,
                        trusted_signers,
                    )?;
                }
                payload = payload.max(measure(
                    receipt,
                    height,
                    root,
                    Some(&item.signer_node_id),
                    signature.threshold,
                    &signature.participants,
                    ctx,
                )?);
                bytes = add(
                    bytes,
                    add(mul(item.signer_node_id.len(), 2)?, item.signature_hex.len())?,
                )?;
                joined = add(
                    joined,
                    add(add(item.signer_node_id.len(), item.signature_hex.len())?, 2)?,
                )?;
            }
            // Sorting and commitment hashing execute in the shared fallible
            // kernel under the caller's same continuous work context.
            bytes = add(bytes, joined)?;
        }
        // serde_json's pinned Vec writer starts at 128 and RawVec geometric
        // growth requests no more than twice the eventual written length.
        // This concerns byte buffers only, not a typed-heap encoded multiplier.
        bytes = add(bytes, add(128, mul(payload, 2)?)?)?;
        // Fixed SHA/hex/commitment text temporaries and binary key/signature
        // decode buffers: all sizes come from the fixed 32/64-byte primitives.
        bytes = add(bytes, 8 * 64 + 2 * 128)?;
        Ok(ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?)
    }
}

fn comparisons<C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    n: usize,
    key: usize,
) -> Result<()> {
    // Audited BTree minimum branching is at least two. At most 11 comparisons
    // per level, each string comparison consumes at most query length+1 bytes.
    let height = n.checked_ilog2().map_or(1, |v| v as usize + 2);
    // Both the admission's borrowed-set/key lookup and the subsequent real
    // sign/verify lookup execute; neither pass gets a free traversal.
    let visits = mul(2, mul(11, height)?)?;
    ctx.charge_work(visits as u64, mul(visits, add(key, 1)?)? as u64)?;
    Ok(())
}
fn preflight_hex(
    receipt: &EffectReceipt,
    node: &str,
    signature: &str,
    keys: &BTreeMap<String, String>,
) -> Result<()> {
    let invalid = || WorldError::ReceiptSignatureInvalid {
        intent_id: receipt.intent_id.clone(),
    };
    let key = keys.get(node).ok_or_else(invalid)?;
    let signature = signature
        .strip_prefix(RECEIPT_SIG_ED25519_PREFIX)
        .ok_or_else(invalid)?;
    // Public decode_hex_array rejects these same lengths, but only after
    // allocating the full decoded Vec. The paid path rejects before that IO.
    if key.len() != 64 || signature.len() != 128 {
        return Err(WorldError::SignatureKeyInvalid.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use oasis7_formal_protocol::incremental_value::ValueIoBudget;
    use oasis7_proto::memory_budget::MemoryBudget;
    use oasis7_wasm_abi::CanonicalCborWorkV1;
    fn receipt() -> EffectReceipt {
        EffectReceipt {
            birth_era: None,
            world: None,
            intent_payload_digest: None,
            intent_id: "fixture".into(),
            status: "ok".into(),
            payload: serde_json::json!({"result":1}),
            cost_cents: None,
            signature: None,
        }
    }
    fn work(bytes: u64) -> CanonicalCborWorkV1 {
        CanonicalCborWorkV1 {
            visits_remaining: 10_000_000,
            bytes_remaining: bytes,
            max_depth: 64,
            max_map_keys: 256,
            max_key_bytes: 4096,
        }
    }
    fn empty_io() -> ValueIoBudget {
        ValueIoBudget {
            nodes_remaining: 0,
            read_bytes_remaining: 0,
            write_bytes_remaining: 0,
        }
    }
    fn low_work(signer: &ReceiptSigner, receipt: &EffectReceipt, keys: &BTreeMap<String, String>) {
        let memory = MemoryBudget::new(8 << 20, 0).unwrap();
        let mut io = empty_io();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(262_144), 1000, || false).unwrap();
        let baseline = memory.used();
        let error = signer
            .admit_receipt_operation(receipt, 1, "root", keys, &mut ctx)
            .unwrap_err();
        assert!(matches!(error.failure, Failure::Control(_)));
        assert!(ctx.is_poisoned());
        drop(error);
        assert_eq!(memory.used(), baseline);
    }
    #[test]
    fn actual_hmac_key_and_foreign_ed_node_are_charged_before_crypto() {
        low_work(
            &ReceiptSigner::hmac_sha256(vec![1; 1 << 20]),
            &receipt(),
            &BTreeMap::new(),
        );
        let private = "07".repeat(32);
        let node = "node".repeat(16_385);
        let foreign = ReceiptSigner::ed25519(&node, &private).unwrap();
        let signer = ReceiptSigner::ed25519("configured-other-node", &private).unwrap();
        let key = SigningKey::from_bytes(&[7; 32]);
        let keys = BTreeMap::from([(node, hex::encode(key.verifying_key().as_bytes()))]);
        let mut input = receipt();
        input.signature = Some(foreign.sign(&input, 1, "root").unwrap());
        signer
            .verify(&input, input.signature.as_ref().unwrap(), &keys, 1, "root")
            .unwrap();
        low_work(&signer, &input, &keys);
        let memory = MemoryBudget::new(8 << 20, 0).unwrap();
        let mut io = empty_io();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(1 << 30), 1000, || false).unwrap();
        let baseline = memory.used();
        let fee = signer
            .admit_receipt_operation(&input, 1, "root", &keys, &mut ctx)
            .unwrap();
        signer
            .verify_with_work(
                &input,
                input.signature.as_ref().unwrap(),
                &keys,
                1,
                "root",
                &mut |v, b| {
                    ctx.charge_work(v, b)
                        .map_err(|_| WorldError::SignatureKeyInvalid)
                },
            )
            .unwrap();
        drop(fee);
        assert_eq!(memory.used(), baseline);
    }
    #[test]
    fn outer_ed_hex_is_rejected_in_admission_and_shape_error_is_prepaid() {
        let signer = ReceiptSigner::ed25519("node", &"07".repeat(32)).unwrap();
        let keys = BTreeMap::from([(
            "node".into(),
            hex::encode(SigningKey::from_bytes(&[7; 32]).verifying_key().as_bytes()),
        )]);
        let mut input = receipt();
        let mut signature = signer.sign(&input, 1, "root").unwrap();
        signature.signature_hex = format!("{RECEIPT_SIG_ED25519_PREFIX}{}", "ab".repeat(65_537));
        input.signature = Some(signature);
        assert!(matches!(
            signer.verify(&input, input.signature.as_ref().unwrap(), &keys, 1, "root"),
            Err(WorldError::SignatureKeyInvalid)
        ));
        let memory = MemoryBudget::new(8 << 20, 0).unwrap();
        let mut io = empty_io();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(1 << 30), 1000, || false).unwrap();
        let baseline = memory.used();
        let error = signer
            .admit_receipt_operation(&input, 1, "root", &keys, &mut ctx)
            .unwrap_err();
        assert!(matches!(
            error.failure,
            Failure::World(WorldError::SignatureKeyInvalid)
        ));
        drop(error);
        assert_eq!(memory.used(), baseline);
        drop(ctx);
        let memory = MemoryBudget::new(2048, 0).unwrap();
        let mut io = empty_io();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(1 << 30), 1000, || false).unwrap();
        let baseline = memory.used();
        let mut invalid = receipt();
        invalid.birth_era = Some(1);
        invalid.intent_id = "x".repeat(65_537);
        let error = signer
            .admit_receipt_operation(&invalid, 1, "root", &keys, &mut ctx)
            .unwrap_err();
        assert!(matches!(error.failure, Failure::Memory(_)));
        drop(error);
        assert_eq!(memory.used(), baseline);
    }
}
