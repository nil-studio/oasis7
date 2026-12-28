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

mod record;
pub use record::*;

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
