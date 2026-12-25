//! Post-commit durable effect outbox records, deterministic `effect_id` derivation,
//! canonical CBOR codecs, and same-key dedup / `effect_id_conflict` circuit-breaker contracts
//! (`DES-WR-SC32-V1` §5.4, §6, §7).

use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;

use super::error::WorldError;
use super::types::WorldTime;
use super::util::to_canonical_cbor;

/// Domain tag for deterministic `SC-32` post-commit outbox `effect_id` derivation.
pub const DURABLE_EFFECT_ID_DOMAIN_V1: &str = "o7.sc32.outbox.effect.v1";

/// Canonical string framing prefix for serialized [`DurableEffectOutboxKeyV1`] map keys.
pub const DURABLE_EFFECT_KEY_PREFIX_V1: &str = "o7outbox1";

/// Reserved non-hex journal key prefix encoding durable outbox mutations inside
/// [`super::world_event::CapabilityAuthorizationEvent::WorldServiceIntentRecorded`].
pub const DURABLE_EFFECT_OUTBOX_JOURNAL_KEY_PREFIX_V1: &str = "o7.sc32.durable_effect_outbox.v1:";

/// Journal key for committed durable outbox record batches.
pub const DURABLE_EFFECT_OUTBOX_JOURNAL_COMMITTED_KEY_V1: &str =
    "o7.sc32.durable_effect_outbox.v1:committed";

/// Journal key for single-record durable outbox lifecycle transitions (`Dispatched`, `Acked`, `ConflictFrozen`).
pub const DURABLE_EFFECT_OUTBOX_JOURNAL_TRANSITIONED_KEY_V1: &str =
    "o7.sc32.durable_effect_outbox.v1:transitioned";

/// Return `true` iff `key` belongs to the reserved durable outbox journal namespace.
pub fn is_durable_outbox_journal_key(key: &str) -> bool {
    key.starts_with(DURABLE_EFFECT_OUTBOX_JOURNAL_KEY_PREFIX_V1)
}

/// Hard upper bound on UTF-8 identifier fields (`world_id`, `execution_receipt_id`, `effect_kind`, `ack_id`).
pub const MAX_DURABLE_OUTBOX_IDENTIFIER_BYTES: usize = 256;

/// Hard upper bound on single durable outbox effect canonical target payload bytes (`64 KiB`).
pub const MAX_DURABLE_OUTBOX_PAYLOAD_BYTES: usize = 64 * 1024;

/// Hard upper bound on durable outbox records emitted by a single command transaction.
pub const MAX_DURABLE_OUTBOX_EFFECTS_PER_COMMAND: usize = 64;

/// Hard upper bound on resident durable outbox records per world ledger.
pub const MAX_DURABLE_OUTBOX_RECORDS: usize = 65_536;

/// Stable fail-closed reason code when a same-key write/ack binds a conflicting digest or payload.
pub const REASON_EFFECT_ID_CONFLICT: &str = "effect_id_conflict";

/// Stable fail-closed reason code when outbox payload, per-command, or ledger bounds are exceeded.
pub const REASON_OUTBOX_CAPACITY_EXCEEDED: &str = "outbox_capacity_exceeded";

/// Structured error returned by durable outbox validation, codec, and conflict-freeze operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DurableEffectOutboxError {
    InvalidField {
        field: &'static str,
        reason: String,
    },
    EffectIdMismatch {
        expected: String,
        actual: String,
    },
    PayloadHashMismatch {
        expected: String,
        actual: String,
    },
    EffectIdConflict {
        key: DurableEffectOutboxKeyV1,
        detail: String,
    },
    OutboxCapacityExceeded {
        detail: String,
    },
    InvalidStateTransition {
        key: DurableEffectOutboxKeyV1,
        from: DurableEffectDispatchStateV1,
        to: DurableEffectDispatchStateV1,
        detail: String,
    },
    Codec {
        detail: String,
    },
}

impl DurableEffectOutboxError {
    pub fn reason_code(&self) -> &'static str {
        match self {
            Self::InvalidField { .. } => "invalid_outbox_field",
            Self::EffectIdMismatch { .. } => "effect_id_mismatch",
            Self::PayloadHashMismatch { .. } => "payload_hash_mismatch",
            Self::EffectIdConflict { .. } => REASON_EFFECT_ID_CONFLICT,
            Self::OutboxCapacityExceeded { .. } => REASON_OUTBOX_CAPACITY_EXCEEDED,
            Self::InvalidStateTransition { .. } => "invalid_outbox_transition",
            Self::Codec { .. } => "outbox_codec_invalid",
        }
    }

    pub fn into_world_error(self) -> WorldError {
        WorldError::DistributedValidationFailed {
            reason: format!("{}: {self}", self.reason_code()),
        }
    }
}

impl fmt::Display for DurableEffectOutboxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidField { field, reason } => {
                write!(f, "invalid durable outbox field `{field}`: {reason}")
            }
            Self::EffectIdMismatch { expected, actual } => write!(
                f,
                "durable outbox effect_id mismatch (expected {expected}, got {actual})"
            ),
            Self::PayloadHashMismatch { expected, actual } => write!(
                f,
                "durable outbox canonical_payload_hash mismatch (expected {expected}, got {actual})"
            ),
            Self::EffectIdConflict { key, detail } => write!(
                f,
                "{REASON_EFFECT_ID_CONFLICT} for ({}, {}, {}): {detail}",
                key.world_id, key.execution_receipt_id, key.effect_id
            ),
            Self::OutboxCapacityExceeded { detail } => {
                write!(f, "{REASON_OUTBOX_CAPACITY_EXCEEDED}: {detail}")
            }
            Self::InvalidStateTransition {
                key,
                from,
                to,
                detail,
            } => write!(
                f,
                "invalid durable outbox transition {from:?} -> {to:?} for ({}, {}, {}): {detail}",
                key.world_id, key.execution_receipt_id, key.effect_id
            ),
            Self::Codec { detail } => write!(f, "durable outbox codec error: {detail}"),
        }
    }
}

impl std::error::Error for DurableEffectOutboxError {}

fn validate_identifier(field: &'static str, value: &str) -> Result<(), DurableEffectOutboxError> {
    if value.is_empty() || value.trim() != value {
        return Err(DurableEffectOutboxError::InvalidField {
            field,
            reason: "must be non-empty without leading or trailing whitespace".to_string(),
        });
    }
    if value.len() > MAX_DURABLE_OUTBOX_IDENTIFIER_BYTES {
        return Err(DurableEffectOutboxError::OutboxCapacityExceeded {
            detail: format!(
                "`{field}` length {} exceeds {MAX_DURABLE_OUTBOX_IDENTIFIER_BYTES} bytes",
                value.len()
            ),
        });
    }
    Ok(())
}

pub fn validate_hex_digest_64(
    field: &'static str,
    value: &str,
) -> Result<(), DurableEffectOutboxError> {
    if value.len() != 64
        || !value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(DurableEffectOutboxError::InvalidField {
            field,
            reason: "expected 64 lowercase ASCII hex characters".to_string(),
        });
    }
    Ok(())
}

/// Compute the lowercase 64-character BLAKE3 hex digest of canonical payload bytes.
pub fn canonical_payload_blake3_hex(payload: &[u8]) -> String {
    blake3::hash(payload).to_hex().to_string()
}

/// Deterministically derive `effect_id` per `DES-WR-SC32-V1` §5.4 item 1 & §7 item 1:
///
/// `BLAKE3("o7.sc32.outbox.effect.v1" || len_be64(world_id) || world_id || len_be64(execution_receipt_id) || execution_receipt_id || effect_ordinal_be64 || len_be64(effect_kind) || effect_kind || len_be64(canonical_target_payload_bytes) || canonical_target_payload_bytes)`
pub fn derive_durable_effect_id_v1(
    world_id: &str,
    execution_receipt_id: &str,
    effect_ordinal: u64,
    effect_kind: &str,
    canonical_target_payload_bytes: &[u8],
) -> Result<String, DurableEffectOutboxError> {
    validate_identifier("world_id", world_id)?;
    validate_identifier("execution_receipt_id", execution_receipt_id)?;
    validate_identifier("effect_kind", effect_kind)?;
    if canonical_target_payload_bytes.len() > MAX_DURABLE_OUTBOX_PAYLOAD_BYTES {
        return Err(DurableEffectOutboxError::OutboxCapacityExceeded {
            detail: format!(
                "canonical_target_payload_bytes length {} exceeds {MAX_DURABLE_OUTBOX_PAYLOAD_BYTES}",
                canonical_target_payload_bytes.len()
            ),
        });
    }
    let mut hasher = blake3::Hasher::new();
    hasher.update(DURABLE_EFFECT_ID_DOMAIN_V1.as_bytes());
    hasher.update(&(world_id.len() as u64).to_be_bytes());
    hasher.update(world_id.as_bytes());
    hasher.update(&(execution_receipt_id.len() as u64).to_be_bytes());
    hasher.update(execution_receipt_id.as_bytes());
    hasher.update(&effect_ordinal.to_be_bytes());
    hasher.update(&(effect_kind.len() as u64).to_be_bytes());
    hasher.update(effect_kind.as_bytes());
    hasher.update(&(canonical_target_payload_bytes.len() as u64).to_be_bytes());
    hasher.update(canonical_target_payload_bytes);
    Ok(hasher.finalize().to_hex().to_string())
}

/// Composite primary key `(world_id, execution_receipt_id, effect_id)` for the post-commit durable
/// effect outbox ledger.
///
/// Ordered lexicographically by `(world_id, execution_receipt_id, effect_id)` and serialized as an
/// injective length-prefixed string (`o7outbox1:<world_len>:<world_id>:<receipt_len>:<receipt_id>:<effect_id>`)
/// so JSON `Snapshot` maps and canonical CBOR maps preserve unambiguous composite keys.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DurableEffectOutboxKeyV1 {
    pub world_id: String,
    pub execution_receipt_id: String,
    pub effect_id: String,
}

impl DurableEffectOutboxKeyV1 {
    pub fn new(
        world_id: impl Into<String>,
        execution_receipt_id: impl Into<String>,
        effect_id: impl Into<String>,
    ) -> Result<Self, DurableEffectOutboxError> {
        let key = Self {
            world_id: world_id.into(),
            execution_receipt_id: execution_receipt_id.into(),
            effect_id: effect_id.into(),
        };
        key.validate()?;
        Ok(key)
    }

    pub fn validate(&self) -> Result<(), DurableEffectOutboxError> {
        validate_identifier("world_id", &self.world_id)?;
        validate_identifier("execution_receipt_id", &self.execution_receipt_id)?;
        validate_hex_digest_64("effect_id", &self.effect_id)
    }

    /// Unambiguous length-prefixed binary encoding:
    /// `world_id_len_be64 || world_id || receipt_id_len_be64 || receipt_id || effect_id_len_be64 || effect_id`.
    pub fn encode_length_prefixed_bytes(&self) -> Vec<u8> {
        let total =
            24 + self.world_id.len() + self.execution_receipt_id.len() + self.effect_id.len();
        let mut out = Vec::with_capacity(total);
        out.extend_from_slice(&(self.world_id.len() as u64).to_be_bytes());
        out.extend_from_slice(self.world_id.as_bytes());
        out.extend_from_slice(&(self.execution_receipt_id.len() as u64).to_be_bytes());
        out.extend_from_slice(self.execution_receipt_id.as_bytes());
        out.extend_from_slice(&(self.effect_id.len() as u64).to_be_bytes());
        out.extend_from_slice(self.effect_id.as_bytes());
        out
    }

    pub fn decode_length_prefixed_bytes(bytes: &[u8]) -> Result<Self, DurableEffectOutboxError> {
        fn read_segment<'a>(
            cursor: &mut &'a [u8],
            field: &'static str,
            max_len: usize,
        ) -> Result<&'a str, DurableEffectOutboxError> {
            if cursor.len() < 8 {
                return Err(DurableEffectOutboxError::Codec {
                    detail: format!("truncated length prefix for `{field}`"),
                });
            }
            let len_u64 = u64::from_be_bytes(cursor[..8].try_into().unwrap());
            let len = usize::try_from(len_u64).map_err(|_| DurableEffectOutboxError::Codec {
                detail: format!("length overflow for `{field}`"),
            })?;
            if len > max_len {
                return Err(DurableEffectOutboxError::OutboxCapacityExceeded {
                    detail: format!("`{field}` length {len} exceeds {max_len}"),
                });
            }
            *cursor = &cursor[8..];
            if cursor.len() < len {
                return Err(DurableEffectOutboxError::Codec {
                    detail: format!("truncated bytes for `{field}`"),
                });
            }
            let (raw, rest) = cursor.split_at(len);
            *cursor = rest;
            std::str::from_utf8(raw).map_err(|_| DurableEffectOutboxError::Codec {
                detail: format!("invalid UTF-8 in `{field}`"),
            })
        }

        let mut cursor = bytes;
        let world_id = read_segment(&mut cursor, "world_id", MAX_DURABLE_OUTBOX_IDENTIFIER_BYTES)?;
        let execution_receipt_id = read_segment(
            &mut cursor,
            "execution_receipt_id",
            MAX_DURABLE_OUTBOX_IDENTIFIER_BYTES,
        )?;
        let effect_id = read_segment(&mut cursor, "effect_id", 64)?;
        if !cursor.is_empty() {
            return Err(DurableEffectOutboxError::Codec {
                detail: "trailing bytes in length-prefixed outbox key".to_string(),
            });
        }
        Self::new(world_id, execution_receipt_id, effect_id)
    }

    pub fn encode_canonical_key_string(&self) -> String {
        format!(
            "{DURABLE_EFFECT_KEY_PREFIX_V1}:{}:{}:{}:{}:{}",
            self.world_id.len(),
            self.world_id,
            self.execution_receipt_id.len(),
            self.execution_receipt_id,
            self.effect_id
        )
    }

    pub fn decode_canonical_key_string(encoded: &str) -> Result<Self, DurableEffectOutboxError> {
        fn parse_decimal_len<'a>(
            rest: &'a str,
            field: &'static str,
        ) -> Result<(usize, &'a str), DurableEffectOutboxError> {
            let (digits, after_colon) =
                rest.split_once(':')
                    .ok_or_else(|| DurableEffectOutboxError::Codec {
                        detail: format!("missing length delimiter for `{field}`"),
                    })?;
            if digits.is_empty()
                || (digits.len() > 1 && digits.starts_with('0'))
                || !digits.bytes().all(|b| b.is_ascii_digit())
            {
                return Err(DurableEffectOutboxError::Codec {
                    detail: format!("non-canonical decimal length for `{field}`"),
                });
            }
            let len = digits
                .parse::<usize>()
                .map_err(|_| DurableEffectOutboxError::Codec {
                    detail: format!("length parse overflow for `{field}`"),
                })?;
            if len > MAX_DURABLE_OUTBOX_IDENTIFIER_BYTES {
                return Err(DurableEffectOutboxError::OutboxCapacityExceeded {
                    detail: format!(
                        "`{field}` length {len} exceeds {MAX_DURABLE_OUTBOX_IDENTIFIER_BYTES}"
                    ),
                });
            }
            Ok((len, after_colon))
        }

        fn take_exact_segment<'a>(
            rest: &'a str,
            len: usize,
            field: &'static str,
        ) -> Result<(&'a str, &'a str), DurableEffectOutboxError> {
            if rest.len() < len || !rest.is_char_boundary(len) {
                return Err(DurableEffectOutboxError::Codec {
                    detail: format!("invalid UTF-8 boundary or truncated `{field}`"),
                });
            }
            let (seg, tail) = rest.split_at(len);
            let tail = tail
                .strip_prefix(':')
                .ok_or_else(|| DurableEffectOutboxError::Codec {
                    detail: format!("missing segment separator after `{field}`"),
                })?;
            Ok((seg, tail))
        }

        let rest = encoded
            .strip_prefix(DURABLE_EFFECT_KEY_PREFIX_V1)
            .and_then(|s| s.strip_prefix(':'))
            .ok_or_else(|| DurableEffectOutboxError::Codec {
                detail: "missing o7outbox1 key prefix".to_string(),
            })?;
        let (world_len, rest) = parse_decimal_len(rest, "world_id")?;
        let (world_id, rest) = take_exact_segment(rest, world_len, "world_id")?;
        let (receipt_len, rest) = parse_decimal_len(rest, "execution_receipt_id")?;
        let (execution_receipt_id, effect_id) =
            take_exact_segment(rest, receipt_len, "execution_receipt_id")?;
        Self::new(world_id, execution_receipt_id, effect_id)
    }
}

impl Serialize for DurableEffectOutboxKeyV1 {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.encode_canonical_key_string())
    }
}

impl<'de> Deserialize<'de> for DurableEffectOutboxKeyV1 {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct KeyVisitor;
        impl Visitor<'_> for KeyVisitor {
            type Value = DurableEffectOutboxKeyV1;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("canonical o7outbox1 length-prefixed outbox key string")
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
                DurableEffectOutboxKeyV1::decode_canonical_key_string(value).map_err(E::custom)
            }
        }
        deserializer.deserialize_str(KeyVisitor)
    }
}

/// Dispatch lifecycle state for a committed [`DurableEffectOutboxRecordV1`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DurableEffectDispatchStateV1 {
    Queued,
    Dispatched,
    Acked,
    ConflictFrozen,
}

impl DurableEffectDispatchStateV1 {
    /// Returns `true` iff a crash-restart recovery scheduler may re-deliver this record
    /// at-least-once to external consumers (`Queued | Dispatched`).
    pub fn is_redeliverable_on_crash_recovery(self) -> bool {
        matches!(self, Self::Queued | Self::Dispatched)
    }
}

/// Optional downstream external acknowledgement bound to an `Acked` outbox entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DurableEffectExternalAckReceiptV1 {
    pub ack_id: String,
    pub acked_at_tick: WorldTime,
    pub downstream_digest: String,
}

impl DurableEffectExternalAckReceiptV1 {
    pub fn validate(&self) -> Result<(), DurableEffectOutboxError> {
        validate_identifier("external_ack_receipt.ack_id", &self.ack_id)?;
        validate_hex_digest_64(
            "external_ack_receipt.downstream_digest",
            &self.downstream_digest,
        )
    }
}

/// Durable audit alert recorded when a conflicting digest or payload attempts to reuse an existing
/// `(world_id, execution_receipt_id, effect_id)` primary key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DurableEffectConflictAlertV1 {
    pub conflicting_descriptor_hash: String,
    pub conflicting_intent_hash: String,
    pub conflicting_payload_hash: String,
    pub detected_at_tick: WorldTime,
    pub reason_code: String,
}

impl DurableEffectConflictAlertV1 {
    pub fn validate(&self) -> Result<(), DurableEffectOutboxError> {
        validate_hex_digest_64(
            "conflict_alert.conflicting_descriptor_hash",
            &self.conflicting_descriptor_hash,
        )?;
        validate_hex_digest_64(
            "conflict_alert.conflicting_intent_hash",
            &self.conflicting_intent_hash,
        )?;
        validate_hex_digest_64(
            "conflict_alert.conflicting_payload_hash",
            &self.conflicting_payload_hash,
        )?;
        if self.reason_code != REASON_EFFECT_ID_CONFLICT {
            return Err(DurableEffectOutboxError::InvalidField {
                field: "conflict_alert.reason_code",
                reason: format!("expected `{REASON_EFFECT_ID_CONFLICT}`"),
            });
        }
        Ok(())
    }
}

/// Input specification for deterministically constructing a [`DurableEffectOutboxRecordV1`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DurableEffectOutboxSpecV1 {
    pub world_id: String,
    pub execution_receipt_id: String,
    pub effect_ordinal: u64,
    pub effect_kind: String,
    pub descriptor_hash: String,
    pub pre_state_root: String,
    pub post_state_root: String,
    pub intent_hash: String,
    pub canonical_payload: Vec<u8>,
}

/// Durable post-commit outbox ledger record (`DES-WR-SC32-V1` §5.4 & §6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DurableEffectOutboxRecordV1 {
    pub world_id: String,
    pub execution_receipt_id: String,
    pub effect_id: String,
    pub effect_ordinal: u64,
    pub effect_kind: String,
    pub descriptor_hash: String,
    pub pre_state_root: String,
    pub post_state_root: String,
    pub intent_hash: String,
    pub canonical_payload: Vec<u8>,
    pub canonical_payload_hash: String,
    pub dispatch_state: DurableEffectDispatchStateV1,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_ack_receipt: Option<DurableEffectExternalAckReceiptV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conflict_alert: Option<DurableEffectConflictAlertV1>,
}

/// Outcome of reconciling an incoming candidate or acknowledgment against an existing record
/// sharing the same `(world_id, execution_receipt_id, effect_id)` primary key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DurableEffectReconcileDecisionV1 {
    /// Identical payload/descriptor/intent digests — idempotent dedup with zero mutation.
    IdempotentNoOp,
    /// Conflicting digest or payload — fail closed with `effect_id_conflict`, preserving the
    /// original record payload untouched and marking `ConflictFrozen` + `conflict_alert`.
    ConflictFreeze {
        frozen_record: Box<DurableEffectOutboxRecordV1>,
        error: DurableEffectOutboxError,
    },
}

impl DurableEffectOutboxRecordV1 {
    pub fn from_spec(spec: DurableEffectOutboxSpecV1) -> Result<Self, DurableEffectOutboxError> {
        let effect_id = derive_durable_effect_id_v1(
            &spec.world_id,
            &spec.execution_receipt_id,
            spec.effect_ordinal,
            &spec.effect_kind,
            &spec.canonical_payload,
        )?;
        let canonical_payload_hash = canonical_payload_blake3_hex(&spec.canonical_payload);
        let record = Self {
            world_id: spec.world_id,
            execution_receipt_id: spec.execution_receipt_id,
            effect_id,
            effect_ordinal: spec.effect_ordinal,
            effect_kind: spec.effect_kind,
            descriptor_hash: spec.descriptor_hash,
            pre_state_root: spec.pre_state_root,
            post_state_root: spec.post_state_root,
            intent_hash: spec.intent_hash,
            canonical_payload: spec.canonical_payload,
            canonical_payload_hash,
            dispatch_state: DurableEffectDispatchStateV1::Queued,
            external_ack_receipt: None,
            conflict_alert: None,
        };
        record.validate()?;
        Ok(record)
    }

    pub fn key(&self) -> DurableEffectOutboxKeyV1 {
        DurableEffectOutboxKeyV1 {
            world_id: self.world_id.clone(),
            execution_receipt_id: self.execution_receipt_id.clone(),
            effect_id: self.effect_id.clone(),
        }
    }

    pub fn validate(&self) -> Result<(), DurableEffectOutboxError> {
        validate_identifier("world_id", &self.world_id)?;
        validate_identifier("execution_receipt_id", &self.execution_receipt_id)?;
        validate_identifier("effect_kind", &self.effect_kind)?;
        validate_hex_digest_64("effect_id", &self.effect_id)?;
        validate_hex_digest_64("descriptor_hash", &self.descriptor_hash)?;
        validate_hex_digest_64("pre_state_root", &self.pre_state_root)?;
        validate_hex_digest_64("post_state_root", &self.post_state_root)?;
        validate_hex_digest_64("intent_hash", &self.intent_hash)?;
        validate_hex_digest_64("canonical_payload_hash", &self.canonical_payload_hash)?;
        if self.canonical_payload.len() > MAX_DURABLE_OUTBOX_PAYLOAD_BYTES {
            return Err(DurableEffectOutboxError::OutboxCapacityExceeded {
                detail: format!(
                    "canonical_payload length {} exceeds {MAX_DURABLE_OUTBOX_PAYLOAD_BYTES}",
                    self.canonical_payload.len()
                ),
            });
        }
        let expected_payload_hash = canonical_payload_blake3_hex(&self.canonical_payload);
        if self.canonical_payload_hash != expected_payload_hash {
            return Err(DurableEffectOutboxError::PayloadHashMismatch {
                expected: expected_payload_hash,
                actual: self.canonical_payload_hash.clone(),
            });
        }
        let expected_effect_id = derive_durable_effect_id_v1(
            &self.world_id,
            &self.execution_receipt_id,
            self.effect_ordinal,
            &self.effect_kind,
            &self.canonical_payload,
        )?;
        if self.effect_id != expected_effect_id {
            return Err(DurableEffectOutboxError::EffectIdMismatch {
                expected: expected_effect_id,
                actual: self.effect_id.clone(),
            });
        }
        match self.dispatch_state {
            DurableEffectDispatchStateV1::Acked => {
                let ack = self.external_ack_receipt.as_ref().ok_or_else(|| {
                    DurableEffectOutboxError::InvalidField {
                        field: "external_ack_receipt",
                        reason: "Acked outbox record requires external_ack_receipt".to_string(),
                    }
                })?;
                ack.validate()?;
                if self.conflict_alert.is_some() {
                    return Err(DurableEffectOutboxError::InvalidField {
                        field: "conflict_alert",
                        reason: "Acked outbox record cannot carry conflict_alert".to_string(),
                    });
                }
            }
            DurableEffectDispatchStateV1::ConflictFrozen => {
                let alert = self.conflict_alert.as_ref().ok_or_else(|| {
                    DurableEffectOutboxError::InvalidField {
                        field: "conflict_alert",
                        reason: "ConflictFrozen outbox record requires conflict_alert".to_string(),
                    }
                })?;
                alert.validate()?;
                if let Some(ack) = &self.external_ack_receipt {
                    ack.validate()?;
                }
            }
            DurableEffectDispatchStateV1::Queued | DurableEffectDispatchStateV1::Dispatched => {
                if self.external_ack_receipt.is_some() {
                    return Err(DurableEffectOutboxError::InvalidField {
                        field: "external_ack_receipt",
                        reason: "non-Acked outbox record must not carry external_ack_receipt"
                            .to_string(),
                    });
                }
                if self.conflict_alert.is_some() {
                    return Err(DurableEffectOutboxError::InvalidField {
                        field: "conflict_alert",
                        reason: "non-ConflictFrozen outbox record must not carry conflict_alert"
                            .to_string(),
                    });
                }
            }
        }
        Ok(())
    }

    /// Validate structural field bounds & payload hash on a candidate submission BEFORE checking
    /// `effect_id` derivation, so a tampered payload reusing an existing `(world_id, receipt_id, effect_id)`
    /// is classified as `effect_id_conflict` rather than bypassing conflict freeze.
    pub fn validate_candidate_envelope(&self) -> Result<(), DurableEffectOutboxError> {
        validate_identifier("world_id", &self.world_id)?;
        validate_identifier("execution_receipt_id", &self.execution_receipt_id)?;
        validate_identifier("effect_kind", &self.effect_kind)?;
        validate_hex_digest_64("effect_id", &self.effect_id)?;
        validate_hex_digest_64("descriptor_hash", &self.descriptor_hash)?;
        validate_hex_digest_64("pre_state_root", &self.pre_state_root)?;
        validate_hex_digest_64("post_state_root", &self.post_state_root)?;
        validate_hex_digest_64("intent_hash", &self.intent_hash)?;
        validate_hex_digest_64("canonical_payload_hash", &self.canonical_payload_hash)?;
        if self.canonical_payload.len() > MAX_DURABLE_OUTBOX_PAYLOAD_BYTES {
            return Err(DurableEffectOutboxError::OutboxCapacityExceeded {
                detail: format!(
                    "canonical_payload length {} exceeds {MAX_DURABLE_OUTBOX_PAYLOAD_BYTES}",
                    self.canonical_payload.len()
                ),
            });
        }
        Ok(())
    }

    /// Returns `true` iff `(descriptor_hash, intent_hash, canonical_payload_hash, canonical_payload)`
    /// and key/ordinal/kind/root bindings match identically.
    pub fn payload_identity_matches(&self, candidate: &Self) -> bool {
        self.world_id == candidate.world_id
            && self.execution_receipt_id == candidate.execution_receipt_id
            && self.effect_id == candidate.effect_id
            && self.effect_ordinal == candidate.effect_ordinal
            && self.effect_kind == candidate.effect_kind
            && self.descriptor_hash == candidate.descriptor_hash
            && self.intent_hash == candidate.intent_hash
            && self.pre_state_root == candidate.pre_state_root
            && self.post_state_root == candidate.post_state_root
            && self.canonical_payload_hash == candidate.canonical_payload_hash
            && self.canonical_payload == candidate.canonical_payload
    }

    /// Reconcile a same-key candidate against this committed record (`DES-WR-SC32-V1` §5.4 item 2):
    /// - Identical `(descriptor_hash, intent_hash, canonical_payload_hash)` & bindings -> `IdempotentNoOp`.
    /// - Any divergence (or already `ConflictFrozen`) -> `ConflictFreeze` with `effect_id_conflict`,
    ///   preserving this original record untouched while attaching the conflict audit alert.
    pub fn reconcile_same_key_candidate(
        &self,
        candidate: &Self,
        detected_at_tick: WorldTime,
    ) -> Result<DurableEffectReconcileDecisionV1, DurableEffectOutboxError> {
        candidate.validate_candidate_envelope()?;
        let key = self.key();
        if key != candidate.key() {
            return Err(DurableEffectOutboxError::InvalidField {
                field: "key",
                reason: "reconcile_same_key_candidate called with distinct keys".to_string(),
            });
        }
        let actual_candidate_payload_hash =
            canonical_payload_blake3_hex(&candidate.canonical_payload);
        if self.dispatch_state == DurableEffectDispatchStateV1::ConflictFrozen {
            return Ok(DurableEffectReconcileDecisionV1::ConflictFreeze {
                frozen_record: Box::new(self.clone()),
                error: DurableEffectOutboxError::EffectIdConflict {
                    key,
                    detail: "record is already frozen due to a prior effect_id_conflict"
                        .to_string(),
                },
            });
        }
        let candidate_hash_consistent =
            candidate.canonical_payload_hash == actual_candidate_payload_hash;
        if candidate_hash_consistent && self.payload_identity_matches(candidate) {
            return Ok(DurableEffectReconcileDecisionV1::IdempotentNoOp);
        }
        let frozen = self.freeze_with_conflict(
            &candidate.descriptor_hash,
            &candidate.intent_hash,
            &actual_candidate_payload_hash,
            detected_at_tick,
        )?;
        Ok(DurableEffectReconcileDecisionV1::ConflictFreeze {
            frozen_record: Box::new(frozen),
            error: DurableEffectOutboxError::EffectIdConflict {
                key,
                detail: "conflicting descriptor_hash, intent_hash, or target payload digest on existing outbox key".to_string(),
            },
        })
    }

    /// Produce a `ConflictFrozen` copy preserving every original field and payload byte while
    /// attaching the audit alert.
    pub fn freeze_with_conflict(
        &self,
        conflicting_descriptor_hash: &str,
        conflicting_intent_hash: &str,
        conflicting_payload_hash: &str,
        detected_at_tick: WorldTime,
    ) -> Result<Self, DurableEffectOutboxError> {
        if self.dispatch_state == DurableEffectDispatchStateV1::ConflictFrozen {
            return Ok(self.clone());
        }
        let alert = DurableEffectConflictAlertV1 {
            conflicting_descriptor_hash: conflicting_descriptor_hash.to_string(),
            conflicting_intent_hash: conflicting_intent_hash.to_string(),
            conflicting_payload_hash: conflicting_payload_hash.to_string(),
            detected_at_tick,
            reason_code: REASON_EFFECT_ID_CONFLICT.to_string(),
        };
        alert.validate()?;
        let mut frozen = self.clone();
        frozen.dispatch_state = DurableEffectDispatchStateV1::ConflictFrozen;
        frozen.conflict_alert = Some(alert);
        frozen.validate()?;
        Ok(frozen)
    }

    /// Transition `Queued | Dispatched -> Dispatched` for crash-restart or post-commit delivery.
    pub fn mark_dispatched(&self) -> Result<Self, DurableEffectOutboxError> {
        match self.dispatch_state {
            DurableEffectDispatchStateV1::Queued | DurableEffectDispatchStateV1::Dispatched => {
                let mut next = self.clone();
                next.dispatch_state = DurableEffectDispatchStateV1::Dispatched;
                next.validate()?;
                Ok(next)
            }
            other => Err(DurableEffectOutboxError::InvalidStateTransition {
                key: self.key(),
                from: other,
                to: DurableEffectDispatchStateV1::Dispatched,
                detail: "only Queued or Dispatched records may be dispatched".to_string(),
            }),
        }
    }

    /// Record an external acknowledgement verifying matching `(descriptor_hash, intent_hash, payload_hash)`.
    /// Conflicting digests fail closed with `ConflictFreeze` (`effect_id_conflict`).
    pub fn apply_external_ack(
        &self,
        descriptor_hash: &str,
        intent_hash: &str,
        payload_hash: &str,
        ack: DurableEffectExternalAckReceiptV1,
        now: WorldTime,
    ) -> Result<Result<Self, (Self, DurableEffectOutboxError)>, DurableEffectOutboxError> {
        validate_hex_digest_64("descriptor_hash", descriptor_hash)?;
        validate_hex_digest_64("intent_hash", intent_hash)?;
        validate_hex_digest_64("payload_hash", payload_hash)?;
        ack.validate()?;
        let key = self.key();
        if self.dispatch_state == DurableEffectDispatchStateV1::ConflictFrozen {
            return Ok(Err((
                self.clone(),
                DurableEffectOutboxError::EffectIdConflict {
                    key,
                    detail: "cannot acknowledge a ConflictFrozen outbox record".to_string(),
                },
            )));
        }
        if self.descriptor_hash != descriptor_hash
            || self.intent_hash != intent_hash
            || self.canonical_payload_hash != payload_hash
        {
            let frozen =
                self.freeze_with_conflict(descriptor_hash, intent_hash, payload_hash, now)?;
            return Ok(Err((
                frozen,
                DurableEffectOutboxError::EffectIdConflict {
                    key,
                    detail: "external ack digest mismatch against committed outbox record"
                        .to_string(),
                },
            )));
        }
        if self.dispatch_state == DurableEffectDispatchStateV1::Acked {
            if self.external_ack_receipt.as_ref() == Some(&ack) {
                return Ok(Ok(self.clone()));
            }
            return Err(DurableEffectOutboxError::InvalidStateTransition {
                key,
                from: DurableEffectDispatchStateV1::Acked,
                to: DurableEffectDispatchStateV1::Acked,
                detail: "outbox record already acknowledged with a different ack receipt"
                    .to_string(),
            });
        }
        let mut next = self.clone();
        next.dispatch_state = DurableEffectDispatchStateV1::Acked;
        next.external_ack_receipt = Some(ack);
        next.validate()?;
        Ok(Ok(next))
    }

    /// Encode this validated record as deterministic canonical CBOR bytes.
    pub fn encode_canonical_cbor(&self) -> Result<Vec<u8>, DurableEffectOutboxError> {
        self.validate()?;
        to_canonical_cbor(self).map_err(|err| DurableEffectOutboxError::Codec {
            detail: format!("canonical CBOR encode failed: {err:?}"),
        })
    }

    /// Decode and verify exact canonical CBOR framing and record invariants.
    pub fn decode_canonical_cbor(bytes: &[u8]) -> Result<Self, DurableEffectOutboxError> {
        let record: Self =
            serde_cbor::from_slice(bytes).map_err(|err| DurableEffectOutboxError::Codec {
                detail: format!("CBOR decode failed: {err}"),
            })?;
        record.validate()?;
        let canonical = record.encode_canonical_cbor()?;
        if canonical.as_slice() != bytes {
            return Err(DurableEffectOutboxError::Codec {
                detail: "non-canonical CBOR encoding rejected".to_string(),
            });
        }
        Ok(record)
    }
}

/// Typed journal mutation payload carried inside
/// [`super::world_event::CapabilityAuthorizationEvent::WorldServiceIntentRecorded`] under the
/// reserved [`DURABLE_EFFECT_OUTBOX_JOURNAL_KEY_PREFIX_V1`] namespace so `world_event.rs`
/// declarations remain untouched for `action_seed_codegen`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum DurableEffectOutboxJournalEventV1 {
    Committed {
        records: Vec<DurableEffectOutboxRecordV1>,
    },
    Transitioned {
        record: Box<DurableEffectOutboxRecordV1>,
    },
}

impl DurableEffectOutboxJournalEventV1 {
    pub fn to_capability_authorization_event(
        &self,
    ) -> Result<super::world_event::CapabilityAuthorizationEvent, DurableEffectOutboxError> {
        let (key, record) = match self {
            Self::Committed { records } => (
                DURABLE_EFFECT_OUTBOX_JOURNAL_COMMITTED_KEY_V1.to_string(),
                serde_json::to_value(records).map_err(|err| DurableEffectOutboxError::Codec {
                    detail: format!("failed to serialize outbox committed journal payload: {err}"),
                })?,
            ),
            Self::Transitioned { record } => (
                DURABLE_EFFECT_OUTBOX_JOURNAL_TRANSITIONED_KEY_V1.to_string(),
                serde_json::to_value(record).map_err(|err| DurableEffectOutboxError::Codec {
                    detail: format!(
                        "failed to serialize outbox transitioned journal payload: {err}"
                    ),
                })?,
            ),
        };
        Ok(
            super::world_event::CapabilityAuthorizationEvent::WorldServiceIntentRecorded {
                key,
                record,
            },
        )
    }

    pub fn try_from_capability_authorization_event(
        event: &super::world_event::CapabilityAuthorizationEvent,
    ) -> Option<Result<Self, DurableEffectOutboxError>> {
        let super::world_event::CapabilityAuthorizationEvent::WorldServiceIntentRecorded {
            key,
            record,
        } = event
        else {
            return None;
        };
        if !is_durable_outbox_journal_key(key) {
            return None;
        }
        if key == DURABLE_EFFECT_OUTBOX_JOURNAL_COMMITTED_KEY_V1 {
            Some(
                serde_json::from_value::<Vec<DurableEffectOutboxRecordV1>>(record.clone())
                    .map(|records| Self::Committed { records })
                    .map_err(|err| DurableEffectOutboxError::Codec {
                        detail: format!("failed to decode outbox committed journal payload: {err}"),
                    }),
            )
        } else if key == DURABLE_EFFECT_OUTBOX_JOURNAL_TRANSITIONED_KEY_V1 {
            Some(
                serde_json::from_value::<DurableEffectOutboxRecordV1>(record.clone())
                    .map(|rec| Self::Transitioned {
                        record: Box::new(rec),
                    })
                    .map_err(|err| DurableEffectOutboxError::Codec {
                        detail: format!(
                            "failed to decode outbox transitioned journal payload: {err}"
                        ),
                    }),
            )
        } else {
            Some(Err(DurableEffectOutboxError::Codec {
                detail: format!("unknown durable outbox journal key '{key}'"),
            }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_digest(byte: u8) -> String {
        hex::encode([byte; 32])
    }

    fn sample_record(ordinal: u64, payload: &[u8]) -> DurableEffectOutboxRecordV1 {
        DurableEffectOutboxRecordV1::from_spec(DurableEffectOutboxSpecV1 {
            world_id: "world:alpha:1".to_string(),
            execution_receipt_id: "rcpt:inst-a:42".to_string(),
            effect_ordinal: ordinal,
            effect_kind: "contract_lifecycle_notice.v1".to_string(),
            descriptor_hash: sample_digest(0x11),
            pre_state_root: sample_digest(0x22),
            post_state_root: sample_digest(0x33),
            intent_hash: sample_digest(0x44),
            canonical_payload: payload.to_vec(),
        })
        .expect("valid sample outbox record")
    }

    #[test]
    fn effect_id_derivation_is_deterministic_and_length_prefix_collision_free() {
        let id1 = derive_durable_effect_id_v1("w1", "r23", 0, "kind_a", b"bc").unwrap();
        let id1_repeat = derive_durable_effect_id_v1("w1", "r23", 0, "kind_a", b"bc").unwrap();
        let boundary_world_shift =
            derive_durable_effect_id_v1("w1r", "23", 0, "kind_a", b"bc").unwrap();
        let boundary_kind_shift =
            derive_durable_effect_id_v1("w1", "r23", 0, "kind_ab", b"c").unwrap();
        let ordinal_shift = derive_durable_effect_id_v1("w1", "r23", 1, "kind_a", b"bc").unwrap();

        assert_eq!(id1, id1_repeat);
        assert_ne!(id1, boundary_world_shift);
        assert_ne!(id1, boundary_kind_shift);
        assert_ne!(id1, ordinal_shift);
    }

    #[test]
    fn composite_key_roundtrips_binary_string_and_json_with_colons() {
        let record = sample_record(3, b"{\"escrow\":\"settled\"}");
        let key = record.key();
        let bin = key.encode_length_prefixed_bytes();
        assert_eq!(
            DurableEffectOutboxKeyV1::decode_length_prefixed_bytes(&bin).unwrap(),
            key
        );

        let mut map = std::collections::BTreeMap::new();
        map.insert(key.clone(), record.clone());
        let json = serde_json::to_vec(&map).unwrap();
        let decoded: std::collections::BTreeMap<
            DurableEffectOutboxKeyV1,
            DurableEffectOutboxRecordV1,
        > = serde_json::from_slice(&json).unwrap();
        assert_eq!(decoded.get(&key), Some(&record));

        let cbor = record.encode_canonical_cbor().unwrap();
        assert_eq!(
            DurableEffectOutboxRecordV1::decode_canonical_cbor(&cbor).unwrap(),
            record
        );
    }

    #[test]
    fn same_key_reconcile_deduplicates_identical_and_freezes_conflicting_payload() {
        let original = sample_record(0, b"payload-v1");
        assert_eq!(
            original
                .reconcile_same_key_candidate(&original.clone(), 9)
                .unwrap(),
            DurableEffectReconcileDecisionV1::IdempotentNoOp
        );

        let mut tampered = original.clone();
        tampered.canonical_payload = b"payload-tampered".to_vec();
        tampered.canonical_payload_hash = canonical_payload_blake3_hex(&tampered.canonical_payload);

        match original
            .reconcile_same_key_candidate(&tampered, 15)
            .unwrap()
        {
            DurableEffectReconcileDecisionV1::ConflictFreeze {
                frozen_record,
                error,
            } => {
                assert_eq!(error.reason_code(), REASON_EFFECT_ID_CONFLICT);
                assert_eq!(
                    frozen_record.dispatch_state,
                    DurableEffectDispatchStateV1::ConflictFrozen
                );
                assert_eq!(frozen_record.canonical_payload, b"payload-v1");
                assert_eq!(
                    frozen_record
                        .conflict_alert
                        .as_ref()
                        .unwrap()
                        .conflicting_payload_hash,
                    tampered.canonical_payload_hash
                );
            }
            other => panic!("expected ConflictFreeze, got {other:?}"),
        }
    }
}
