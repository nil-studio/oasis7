//! Closed Host metadata projection through the existing paid canonical decoder.
//! Hidden fields are explicitly prepaid by DecodeFrame; Serialize only reproduces
//! the sealed envelope and does not qualify arbitrary additional owned graphs.
use crate::stage_s1_host_ledger::OwnedReceipt;
use oasis7_client_api::orthogonal_response::{AuthorityOperation, DecimalU64, IntentReceipt};
use oasis7_proto::budgeted_cbor::{CborSpan, DecodeError, DecodeFrame, DecodeResult};
use oasis7_runtime::stage_s1::prepared_batch::StageS1OriginalKind;
use serde::Serialize;
fn invalid() -> DecodeError {
    DecodeError::Invalid
}
struct Bytes<'a>(&'a [u8]);
impl Serialize for Bytes<'_> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_bytes(self.0)
    }
}
pub(crate) struct ColdOperation {
    pub(crate) kind: StageS1OriginalKind,
    pub(crate) original: Vec<u8>,
    pub(crate) actor: [u8; 32],
    pub(crate) epoch: u32,
    pub(crate) sequence: u64,
    pub(crate) receipt: OwnedReceipt,
}
pub(crate) struct SealedOriginal {
    inner: Vec<u8>,
    pub(crate) hash: [u8; 32],
    pub(crate) parent: [u8; 32],
    pub(crate) tick: u64,
    pub(crate) epoch: u64,
    pub(crate) operations: Vec<ColdOperation>,
}
impl Serialize for SealedOriginal {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        (
            "oasis7.host.sealed-original.v1",
            Bytes(&self.inner),
            self.hash,
        )
            .serialize(s)
    }
}
fn span(_d: &mut DecodeFrame<'_, '_>, s: CborSpan, _depth: usize) -> DecodeResult<CborSpan> {
    Ok(s)
}
fn byte(d: &mut DecodeFrame<'_, '_>, s: CborSpan, depth: usize) -> DecodeResult<u8> {
    d.integer(s, depth)
}
fn array(d: &mut DecodeFrame<'_, '_>, s: CborSpan, depth: usize) -> DecodeResult<[u8; 32]> {
    d.fixed_array(s, depth, byte)
}
fn decimal(d: &mut DecodeFrame<'_, '_>, s: CborSpan, depth: usize) -> DecodeResult<DecimalU64> {
    let value = d.text(s, depth)?;
    if value.is_empty()
        || value.len() > 20
        || value.len() > 1 && value.starts_with('0')
        || !value.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(invalid());
    }
    value
        .parse::<u64>()
        .map(DecimalU64::from)
        .map_err(|_| invalid())
}
fn required<const N: usize>(fields: [Option<CborSpan>; N]) -> DecodeResult<[CborSpan; N]> {
    if fields.iter().any(Option::is_none) {
        return Err(invalid());
    }
    Ok(fields.map(Option::unwrap))
}
fn authority(
    d: &mut DecodeFrame<'_, '_>,
    s: CborSpan,
    depth: usize,
) -> DecodeResult<AuthorityOperation> {
    let f = required(d.fields(
        s,
        [
            "actor_pubkey",
            "session_epoch",
            "commit_tick",
            "receipt_hash",
            "repeated",
        ],
        None,
        depth,
    )?)?;
    Ok(AuthorityOperation {
        actor_pubkey: array(d, f[0], depth + 1)?,
        session_epoch: d.integer(f[1], depth + 1)?,
        commit_tick: decimal(d, f[2], depth + 1)?,
        receipt_hash: array(d, f[3], depth + 1)?,
        repeated: d.boolean(f[4], depth + 1)?,
    })
}
fn intent(d: &mut DecodeFrame<'_, '_>, s: CborSpan, depth: usize) -> DecodeResult<IntentReceipt> {
    let f = required(d.fields(
        s,
        [
            "actor_pubkey",
            "session_epoch",
            "client_seq",
            "commit_tick",
            "original_intent_digest",
            "receipt_hash",
            "outcome_code",
        ],
        None,
        depth,
    )?)?;
    Ok(IntentReceipt {
        actor_pubkey: array(d, f[0], depth + 1)?,
        session_epoch: d.integer(f[1], depth + 1)?,
        client_seq: decimal(d, f[2], depth + 1)?,
        commit_tick: decimal(d, f[3], depth + 1)?,
        original_intent_digest: array(d, f[4], depth + 1)?,
        receipt_hash: array(d, f[5], depth + 1)?,
        outcome_code: d.integer(f[6], depth + 1)?,
    })
}
fn operation(
    d: &mut DecodeFrame<'_, '_>,
    s: CborSpan,
    depth: usize,
) -> DecodeResult<ColdOperation> {
    let f = d.fixed_array::<CborSpan, 11>(s, depth, span)?;
    let kind = match d.integer::<u8>(f[0], depth + 1)? {
        1 => StageS1OriginalKind::Intent,
        2 => StageS1OriginalKind::Register,
        3 => StageS1OriginalKind::Revoke,
        _ => return Err(invalid()),
    };
    let original = d.sequence(f[1], depth + 1, byte)?;
    let digest = array(d, f[2], depth + 1)?;
    d.work(original.len(), depth + 1)?;
    if *blake3::hash(&original).as_bytes() != digest {
        return Err(invalid());
    }
    let actor = array(d, f[4], depth + 1)?;
    let epoch = d.integer(f[5], depth + 1)?;
    let sequence = d.integer(f[6], depth + 1)?;
    let receipt = match kind {
        StageS1OriginalKind::Intent => {
            let r = intent(d, f[10], depth + 1)?;
            if r.actor_pubkey != actor
                || r.session_epoch != epoch
                || r.client_seq.get() != sequence
                || r.original_intent_digest != digest
            {
                return Err(invalid());
            }
            OwnedReceipt::Intent(r)
        }
        StageS1OriginalKind::Register | StageS1OriginalKind::Revoke => {
            let r = authority(d, f[10], depth + 1)?;
            if r.actor_pubkey != actor || r.session_epoch != epoch || r.repeated {
                return Err(invalid());
            }
            if kind == StageS1OriginalKind::Register {
                OwnedReceipt::Register(r)
            } else {
                OwnedReceipt::Revoke(r)
            }
        }
    };
    Ok(ColdOperation {
        kind,
        original,
        actor,
        epoch,
        sequence,
        receipt,
    })
}
pub(crate) fn build(d: &mut DecodeFrame<'_, '_>, s: CborSpan) -> DecodeResult<SealedOriginal> {
    let outer = d.fixed_array::<CborSpan, 3>(s, 0, span)?;
    if d.text(outer[0], 1)? != "oasis7.host.sealed-original.v1" {
        return Err(invalid());
    }
    let (major, length, start) = d.head(outer[1].start(), 1)?;
    let length = usize::try_from(length).map_err(|_| invalid())?;
    if major != 2 || start.checked_add(length) != Some(outer[1].end()) {
        return Err(invalid());
    }
    let inner_span = d.span(start, outer[1].end())?;
    d.work(length, 1)?;
    let hash = array(d, outer[2], 1)?;
    if *blake3::hash(d.bytes(inner_span)?).as_bytes() != hash {
        return Err(invalid());
    }
    let fields = d.fixed_array::<CborSpan, 14>(inner_span, 1, span)?;
    if d.text(fields[0], 2)? != "oasis7.host.original.v1" {
        return Err(invalid());
    }
    let tick = d.integer(fields[1], 2)?;
    let epoch = d.integer(fields[2], 2)?;
    let parent = array(d, fields[9], 2)?;
    let (major, count, _) = d.head(fields[11].start(), 2)?;
    if major != 4 || count > 128 {
        return Err(invalid());
    }
    let operations = d.sequence(fields[11], 2, operation)?;
    for op in &operations {
        let receipt_tick = match &op.receipt {
            OwnedReceipt::Intent(r) => r.commit_tick.get(),
            OwnedReceipt::Register(r) | OwnedReceipt::Revoke(r) => r.commit_tick.get(),
        };
        if receipt_tick != tick {
            return Err(invalid());
        }
    }
    d.pay(length)?;
    let mut inner = Vec::with_capacity(length);
    if inner.capacity() != length {
        return Err(DecodeError::Memory);
    }
    inner.extend_from_slice(d.bytes(inner_span)?);
    Ok(SealedOriginal {
        inner,
        hash,
        parent,
        tick,
        epoch,
        operations,
    })
}
