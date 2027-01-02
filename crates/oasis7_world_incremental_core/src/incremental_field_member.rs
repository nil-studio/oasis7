//! Provisional generic-field members retaining their original semantic key.
//! Raw reads authenticate ranges, not typed fields, business identity or World.
pub use crate::incremental_projection::{
    FieldDescriptor, FieldDestination, FieldOwner, FieldShape,
};
pub use crate::incremental_semantic_key::{SemanticKeyBudget, SemanticKeyError};
pub use crate::incremental_world_field_key::{WorldFieldKeyV1, WorldFieldRecordKindV1};
use crate::{
    incremental_ledger_value::{ledger_value_len_v1, write_ledger_value_v1},
    incremental_semantic_key::{SemanticKeyV1, hash_semantic_key_v1, write_semantic_key_v1},
};
use oasis7_formal_protocol::incremental_record_root::{RECORD_ROOT_BYTES, RecordRootRefV1};
use oasis7_formal_protocol::incremental_value::{
    ValueIoBudget, ValueNodeWriter, ValueStreamWriter, ValueTreeError,
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
use oasis7_world_state::{MaterialLedgerId, state::ProductValidationDeliveryCursor};
use std::io::{self, Write};

pub const FIELD_MEMBER_DOMAIN: &[u8] = b"oasis7.iws.field-member.v1\0";
pub const FIELD_MEMBER_HEADER_BYTES: usize = FIELD_MEMBER_DOMAIN.len() + 19;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum MemberPayloadCodecV1 {
    Unit = 1,
    U64 = 2,
    I64 = 3,
    Bool = 4,
    Text = 5,
    Ledger = 6,
    Bytes = 7,
    DeliveryCursor = 8,
    IdentityU64Triple = 9,
    RecordRoot = 10,
    FixedU64x7 = 11,
    U128 = 12,
    IdentityU128Triple = 13,
    FixedU128x7 = 14,
    IdentityU128Quad = 15,
}
impl MemberPayloadCodecV1 {
    fn parse(tag: u8) -> Result<Self, &'static str> {
        Ok(match tag {
            1 => Self::Unit,
            2 => Self::U64,
            3 => Self::I64,
            4 => Self::Bool,
            5 => Self::Text,
            6 => Self::Ledger,
            7 => Self::Bytes,
            8 => Self::DeliveryCursor,
            9 => Self::IdentityU64Triple,
            10 => Self::RecordRoot,
            11 => Self::FixedU64x7,
            12 => Self::U128,
            13 => Self::IdentityU128Triple,
            14 => Self::FixedU128x7,
            15 => Self::IdentityU128Quad,
            _ => return Err("member payload codec"),
        })
    }
    fn framing(self, kind: WorldFieldRecordKindV1, length: u64) -> Result<(), &'static str> {
        if !(matches!((kind, self), (WorldFieldRecordKindV1::Bytes, Self::Bytes))
            || kind == WorldFieldRecordKindV1::Entry && self != Self::Bytes)
        {
            return Err("member key/payload kind");
        }
        if self == Self::IdentityU64Triple && length < 32 {
            return Err("member identity triple length");
        }
        if self == Self::IdentityU128Triple && length < 56 {
            return Err("member identity u128 triple length");
        }
        if self == Self::IdentityU128Quad && length < 72 {
            return Err("member identity u128 quad length");
        }
        let fixed = match self {
            Self::Unit => Some(0),
            Self::U64 | Self::I64 => Some(8),
            Self::U128 => Some(16),
            Self::Bool => Some(1),
            Self::DeliveryCursor => Some(16),
            Self::RecordRoot => Some(RECORD_ROOT_BYTES as u64),
            Self::FixedU64x7 => Some(7 * 8),
            Self::FixedU128x7 => Some(7 * 16),
            _ => None,
        };
        if fixed.is_some_and(|n| n != length) {
            return Err("member fixed payload length");
        }
        Ok(())
    }
}
#[derive(Clone, Copy)]
pub enum MemberPayloadRefV1<'a> {
    Unit,
    U64(u64),
    I64(i64),
    Bool(bool),
    Text(&'a str),
    Ledger(&'a MaterialLedgerId),
    Bytes(&'a [u8]),
    DeliveryCursor(&'a ProductValidationDeliveryCursor),
    IdentityU64Triple {
        identity: &'a str,
        amounts: [u64; 3],
    },
    RecordRoot(&'a RecordRootRefV1),
    FixedU64x7([u64; 7]),
    U128(u128),
    IdentityU128Triple {
        identity: &'a str,
        amounts: [u128; 3],
    },
    FixedU128x7([u128; 7]),
    IdentityU128Quad {
        identity: &'a str,
        amounts: [u128; 4],
    },
}
impl MemberPayloadRefV1<'_> {
    fn profile(self) -> Result<(MemberPayloadCodecV1, u64), &'static str> {
        let length = |n| u64::try_from(n).map_err(|_| "member payload length");
        Ok(match self {
            Self::Unit => (MemberPayloadCodecV1::Unit, 0),
            Self::U64(_) => (MemberPayloadCodecV1::U64, 8),
            Self::I64(_) => (MemberPayloadCodecV1::I64, 8),
            Self::Bool(_) => (MemberPayloadCodecV1::Bool, 1),
            Self::Text(s) => (MemberPayloadCodecV1::Text, length(s.len())?),
            Self::Ledger(v) => (MemberPayloadCodecV1::Ledger, ledger_value_len_v1(v)?),
            Self::Bytes(b) => (MemberPayloadCodecV1::Bytes, length(b.len())?),
            Self::DeliveryCursor(_) => (MemberPayloadCodecV1::DeliveryCursor, 16),
            Self::IdentityU64Triple { identity, .. } => (
                MemberPayloadCodecV1::IdentityU64Triple,
                length(identity.len())?
                    .checked_add(32)
                    .ok_or("member identity triple overflow")?,
            ),
            Self::RecordRoot(value) => {
                value.canonical_bytes().map_err(|_| "member record root")?;
                (MemberPayloadCodecV1::RecordRoot, RECORD_ROOT_BYTES as u64)
            }
            Self::FixedU64x7(_) => (MemberPayloadCodecV1::FixedU64x7, 7 * 8),
            Self::U128(_) => (MemberPayloadCodecV1::U128, 16),
            Self::IdentityU128Triple { identity, .. } => (
                MemberPayloadCodecV1::IdentityU128Triple,
                length(identity.len())?
                    .checked_add(56)
                    .ok_or("member identity u128 triple overflow")?,
            ),
            Self::FixedU128x7(_) => (MemberPayloadCodecV1::FixedU128x7, 7 * 16),
            Self::IdentityU128Quad { identity, .. } => (
                MemberPayloadCodecV1::IdentityU128Quad,
                length(identity.len())?
                    .checked_add(72)
                    .ok_or("member identity u128 quad overflow")?,
            ),
        })
    }
    fn write(self, output: &mut impl Write) -> io::Result<()> {
        match self {
            Self::IdentityU64Triple { identity, amounts } => {
                output.write_all(&(identity.len() as u64).to_be_bytes())?;
                output.write_all(identity.as_bytes())?;
                for amount in amounts {
                    output.write_all(&amount.to_be_bytes())?;
                }
                Ok(())
            }
            Self::RecordRoot(reference) => {
                let bytes = reference.canonical_bytes().map_err(|_| {
                    io::Error::new(io::ErrorKind::InvalidData, "member record root")
                })?;
                output.write_all(&bytes)
            }
            Self::IdentityU128Triple { identity, amounts } => {
                output.write_all(&(identity.len() as u64).to_be_bytes())?;
                output.write_all(identity.as_bytes())?;
                for amount in amounts {
                    output.write_all(&amount.to_be_bytes())?;
                }
                Ok(())
            }
            Self::IdentityU128Quad { identity, amounts } => {
                output.write_all(&(identity.len() as u64).to_be_bytes())?;
                output.write_all(identity.as_bytes())?;
                for amount in amounts {
                    output.write_all(&amount.to_be_bytes())?;
                }
                Ok(())
            }
            Self::FixedU64x7(values) => {
                for value in values {
                    output.write_all(&value.to_be_bytes())?;
                }
                Ok(())
            }
            Self::FixedU128x7(values) => {
                for value in values {
                    output.write_all(&value.to_be_bytes())?;
                }
                Ok(())
            }
            Self::Unit => Ok(()),
            Self::U64(v) => output.write_all(&v.to_be_bytes()),
            Self::U128(v) => output.write_all(&v.to_be_bytes()),
            Self::I64(v) => output.write_all(&v.to_be_bytes()),
            Self::Bool(v) => output.write_all(&[u8::from(v)]),
            Self::Text(s) => output.write_all(s.as_bytes()),
            Self::Ledger(v) => write_ledger_value_v1(v, output).map(|_| ()),
            Self::Bytes(b) => output.write_all(b),
            Self::DeliveryCursor(cursor) => {
                let ProductValidationDeliveryCursor {
                    event_id_era,
                    routed_through_event_id,
                } = cursor;
                output.write_all(&event_id_era.to_be_bytes())?;
                output.write_all(&routed_through_event_id.to_be_bytes())
            }
        }
    }
}
#[derive(Debug, Clone, Copy)]
pub struct MemberRecordLimitsV1 {
    pub semantic_bytes: u64,
    pub payload_bytes: u64,
    pub record_bytes: u64,
}
/// Expected declared profile; payload semantics remain the owner's job.
#[derive(Debug, Clone, Copy)]
pub struct MemberReadProfileV1 {
    pub codec: MemberPayloadCodecV1,
    pub semantic_bytes: u64,
    pub limits: MemberRecordLimitsV1,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemberRecordInfoV1 {
    pub codec: MemberPayloadCodecV1,
    pub semantic_bytes: u64,
    pub payload_bytes: u64,
}
impl MemberRecordInfoV1 {
    fn total(self, field_bytes: usize) -> Result<u64, ValueTreeError> {
        (FIELD_MEMBER_HEADER_BYTES as u64)
            .checked_add(field_bytes as u64)
            .and_then(|n| n.checked_add(self.semantic_bytes))
            .and_then(|n| n.checked_add(self.payload_bytes))
            .ok_or(ValueTreeError::Invalid("member record length overflow"))
    }
    fn admit(self, total: u64, limits: MemberRecordLimitsV1) -> Result<(), ValueTreeError> {
        if self.semantic_bytes > limits.semantic_bytes
            || self.payload_bytes > limits.payload_bytes
            || total > limits.record_bytes
        {
            return Err(ValueTreeError::ResourceLimited("member record lengths"));
        }
        Ok(())
    }
}
pub struct MemberRecordV1 {
    pub field_key: WorldFieldKeyV1,
    pub value_root: [u8; 32],
    pub info: MemberRecordInfoV1,
}
pub struct MemberRecordWriteContext<'a, W, C> {
    pub sink: &'a mut W,
    pub memory: &'a MemoryBudget,
    pub io: &'a mut ValueIoBudget,
    pub key_work: &'a mut SemanticKeyBudget,
    pub limits: MemberRecordLimitsV1,
    pub cancelled: C,
}
impl<W, C: FnMut() -> bool> MemberRecordWriteContext<'_, W, C> {
    pub fn as_presence(
        &mut self,
    ) -> crate::incremental_field_presence::PresenceRecordWriteContext<'_, W, &mut C> {
        crate::incremental_field_presence::PresenceRecordWriteContext {
            sink: &mut *self.sink,
            memory: self.memory,
            io: &mut *self.io,
            key_work: &mut *self.key_work,
            limits: crate::incremental_field_presence::PresenceRecordLimitsV1 {
                semantic_bytes: self.limits.semantic_bytes,
                record_bytes: self.limits.record_bytes,
            },
            cancelled: &mut self.cancelled,
        }
    }

    pub fn with_cancel<'b, F: FnMut() -> bool + 'b>(
        &'b mut self,
        mut cancel: F,
    ) -> MemberRecordWriteContext<'b, W, impl FnMut() -> bool + 'b> {
        let inner = &mut self.cancelled;
        MemberRecordWriteContext {
            sink: &mut *self.sink,
            memory: self.memory,
            io: &mut *self.io,
            key_work: &mut *self.key_work,
            limits: self.limits,
            cancelled: move || cancel() || inner(),
        }
    }
}
#[derive(Debug)]
pub enum MemberRecordError {
    Key(SemanticKeyError),
    Value(ValueTreeError),
    Invalid(&'static str),
    Io(io::Error),
}
impl std::fmt::Display for MemberRecordError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Key(e) => e.fmt(f),
            Self::Value(e) => e.fmt(f),
            Self::Invalid(e) => f.write_str(e),
            Self::Io(e) => e.fmt(f),
        }
    }
}
impl std::error::Error for MemberRecordError {}
impl From<ValueTreeError> for MemberRecordError {
    fn from(e: ValueTreeError) -> Self {
        Self::Value(e)
    }
}

/// Creates only provisional pages. The caller owns source/output admission,
/// field registration and publication; no complete key or payload is copied.
pub fn write_member_record_v1<K: SemanticKeyV1 + ?Sized, W: ValueNodeWriter, C: FnMut() -> bool>(
    field: FieldDescriptor,
    kind: WorldFieldRecordKindV1,
    key: &K,
    payload: MemberPayloadRefV1<'_>,
    context: &mut MemberRecordWriteContext<'_, W, C>,
) -> Result<MemberRecordV1, MemberRecordError> {
    if (context.cancelled)() {
        return Err(ValueTreeError::Cancelled.into());
    }
    let (codec, payload_bytes) = payload.profile().map_err(MemberRecordError::Invalid)?;
    codec
        .framing(kind, payload_bytes)
        .map_err(MemberRecordError::Invalid)?;
    let _metadata = context
        .memory
        .reserve(4096, MemoryClass::Ordinary)
        .map_err(ValueTreeError::Memory)?;
    let semantic = hash_semantic_key_v1(
        key,
        context.memory,
        MemoryClass::Ordinary,
        context.key_work,
        &mut context.cancelled,
    )
    .map_err(MemberRecordError::Key)?;
    let field_key = WorldFieldKeyV1::new(field, kind, Some(semantic.digest))
        .map_err(MemberRecordError::Invalid)?;
    let info = MemberRecordInfoV1 {
        codec,
        semantic_bytes: semantic.encoded_bytes,
        payload_bytes,
    };
    let total = info.total(field_key.as_bytes().len())?;
    info.admit(total, context.limits)?;
    let mut header = [0; FIELD_MEMBER_HEADER_BYTES];
    let p = FIELD_MEMBER_DOMAIN.len();
    header[..p].copy_from_slice(FIELD_MEMBER_DOMAIN);
    header[p..p + 2].copy_from_slice(&(field_key.as_bytes().len() as u16).to_be_bytes());
    header[p + 2] = codec as u8;
    header[p + 3..p + 11].copy_from_slice(&info.semantic_bytes.to_be_bytes());
    header[p + 11..].copy_from_slice(&info.payload_bytes.to_be_bytes());
    let mut writer = ValueStreamWriter::new(
        context.sink,
        context.memory,
        context.io,
        total,
        &mut context.cancelled,
    )?;
    let writing = (|| {
        writer.write_all(&header)?;
        writer.write_all(field_key.as_bytes())?;
        write_semantic_key_v1(key, &mut writer)?;
        payload.write(&mut writer)
    })();
    // A writer error retains its original budget/cancel cause in finish.
    let root = writer.finish()?;
    writing.map_err(MemberRecordError::Io)?;
    if root.0.logical_len != total {
        return Err(MemberRecordError::Invalid("member written length"));
    }
    Ok(MemberRecordV1 {
        field_key,
        value_root: root.digest()?,
        info,
    })
}

#[path = "incremental_field_member_read.rs"]
mod read;
pub(crate) use read::read_member_record_codecs_v1;
pub use read::read_member_record_header_v1;
pub use read::read_member_record_key_v1;
pub use read::{read_member_record_profile_v1, read_member_record_v1};

#[cfg(test)]
#[path = "incremental_field_member_tests.rs"]
mod tests;
