//! `SC-32` 4-class institution freeze, governed single-pilot exclusivity metadata,
//! Tier-2 `escrow_holds` records, semantic operation keys, `InstitutionExecutionReceiptV1`,
//! replayable `InstitutionJournalEventV1`, and content-addressed `InstitutionMigrationReportV1`
//! (`DES-WR-SC32-V1` §4.1, §5.1–§5.3, §6, §7, §10.1; `AC-43` / `PRD-WORLD_RUNTIME-045`).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use oasis7_agent_api::world_action::ResourceKind;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de, de::DeserializeOwned};

use super::durable_effect_outbox::validate_hex_digest_64;
use super::error::WorldError;
use super::types::WorldTime;
use super::util::{sha256_hex, to_canonical_cbor};
use super::world_event::CapabilityAuthorizationEvent;

pub const INSTITUTION_MIGRATION_CONTRACT_ID_V1: &str = "institution-migration-v1";
pub const INSTITUTION_EXECUTION_RECEIPT_DOMAIN_V1: &str = "o7.sc32.institution.receipt.v1";
pub const INSTITUTION_ESCROW_DIGEST_DOMAIN_V1: &str = "o7.sc32.institution.escrow_digest.v1";
pub const ESCROW_HOLD_KEY_PREFIX_V1: &str = "o7escrow1";
pub const COMMAND_OPERATION_KEY_PREFIX_V1: &str = "o7opkey1";
pub const INSTITUTION_MIGRATION_JOURNAL_KEY_PREFIX_V1: &str = "o7.sc32.institution_migration.v1:";
pub const INSTITUTION_MIGRATION_JOURNAL_PILOT_ACTIVATED_KEY_V1: &str =
    "o7.sc32.institution_migration.v1:pilot_activated";
pub const INSTITUTION_MIGRATION_JOURNAL_PILOT_FREEZE_UPDATED_KEY_V1: &str =
    "o7.sc32.institution_migration.v1:pilot_freeze_updated";
pub const INSTITUTION_MIGRATION_JOURNAL_COMMAND_SETTLED_KEY_V1: &str =
    "o7.sc32.institution_migration.v1:command_settled";

pub fn is_institution_migration_journal_key(key: &str) -> bool {
    key.starts_with(INSTITUTION_MIGRATION_JOURNAL_KEY_PREFIX_V1)
}

pub const MAX_ESCROW_IDENTIFIER_BYTES: usize = 256;
pub const MAX_ESCROW_LEGS_PER_INTENT: usize = 32;
pub const MAX_ESCROW_INTENTS_PER_COMMAND: usize = 16;
pub const MAX_ESCROW_AUTHORIZED_PARTIES: usize = 32;
pub const MAX_ESCROW_HOLDS_RECORDS: usize = 65_536;
pub const MAX_INSTITUTION_EXECUTION_RECEIPTS: usize = 65_536;

pub const REASON_PILOT_NOT_ACTIVATED: &str = "pilot_not_activated";
pub const REASON_PILOT_EXCLUSIVITY_VIOLATION: &str = "pilot_exclusivity_violation";
pub const REASON_PILOT_ADMISSION_FROZEN: &str = "pilot_admission_frozen";
pub const REASON_TARGET_INSTANCE_MISSING: &str = "target_instance_missing";
pub const REASON_TARGET_INSTANCE_MISMATCH: &str = "target_instance_mismatch";
pub const REASON_ARTIFACT_OR_EPOCH_MISMATCH: &str = "artifact_or_epoch_mismatch";
pub const REASON_ESCROW_CONSERVATION_VIOLATION: &str = "escrow_conservation_violation";
pub const REASON_ESCROW_INSUFFICIENT_BALANCE: &str = "escrow_insufficient_balance";
pub const REASON_ESCROW_UNAUTHORIZED_PARTY: &str = "escrow_unauthorized_party";
pub const REASON_ESCROW_CAPACITY_EXCEEDED: &str = "escrow_capacity_exceeded";
pub const REASON_IDEMPOTENCY_CONFLICT: &str = "idempotency_conflict";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstitutionEscrowError {
    code: &'static str,
    detail: String,
}

impl InstitutionEscrowError {
    pub fn new(code: &'static str, detail: impl Into<String>) -> Self {
        Self {
            code,
            detail: detail.into(),
        }
    }
    pub fn invalid_field(field: &'static str, reason: impl fmt::Display) -> Self {
        Self::new("invalid_institution_field", format!("`{field}`: {reason}"))
    }
    pub fn pilot_not_activated(d: impl Into<String>) -> Self {
        Self::new(REASON_PILOT_NOT_ACTIVATED, d)
    }
    pub fn exclusivity(d: impl Into<String>) -> Self {
        Self::new(REASON_PILOT_EXCLUSIVITY_VIOLATION, d)
    }
    pub fn frozen(d: impl Into<String>) -> Self {
        Self::new(REASON_PILOT_ADMISSION_FROZEN, d)
    }
    pub fn target_missing(d: impl Into<String>) -> Self {
        Self::new(REASON_TARGET_INSTANCE_MISSING, d)
    }
    pub fn target_mismatch(d: impl Into<String>) -> Self {
        Self::new(REASON_TARGET_INSTANCE_MISMATCH, d)
    }
    pub fn artifact_mismatch(d: impl Into<String>) -> Self {
        Self::new(REASON_ARTIFACT_OR_EPOCH_MISMATCH, d)
    }
    pub fn conservation(d: impl Into<String>) -> Self {
        Self::new(REASON_ESCROW_CONSERVATION_VIOLATION, d)
    }
    pub fn insufficient_balance(d: impl Into<String>) -> Self {
        Self::new(REASON_ESCROW_INSUFFICIENT_BALANCE, d)
    }
    pub fn unauthorized(d: impl Into<String>) -> Self {
        Self::new(REASON_ESCROW_UNAUTHORIZED_PARTY, d)
    }
    pub fn capacity(d: impl Into<String>) -> Self {
        Self::new(REASON_ESCROW_CAPACITY_EXCEEDED, d)
    }
    pub fn idempotency_conflict(d: impl Into<String>) -> Self {
        Self::new(REASON_IDEMPOTENCY_CONFLICT, d)
    }
    pub fn codec(d: impl Into<String>) -> Self {
        Self::new("institution_codec_invalid", d)
    }
    pub fn reason_code(&self) -> &'static str {
        self.code
    }
    pub fn detail(&self) -> &str {
        &self.detail
    }
    pub fn into_world_error(self) -> WorldError {
        WorldError::DistributedValidationFailed {
            reason: self.to_string(),
        }
    }
}

impl fmt::Display for InstitutionEscrowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.detail)
    }
}
impl std::error::Error for InstitutionEscrowError {}

fn check_id(field: &'static str, v: &str) -> Result<(), InstitutionEscrowError> {
    if v.is_empty() || v.trim() != v {
        return Err(InstitutionEscrowError::invalid_field(
            field,
            "empty/trimmed",
        ));
    }
    if v.len() > MAX_ESCROW_IDENTIFIER_BYTES {
        return Err(InstitutionEscrowError::capacity(field));
    }
    Ok(())
}

fn check_ids(pairs: &[(&'static str, &str)]) -> Result<(), InstitutionEscrowError> {
    pairs.iter().try_for_each(|&(f, v)| check_id(f, v))
}

fn check_hex64(field: &'static str, v: &str) -> Result<(), InstitutionEscrowError> {
    validate_hex_digest_64(field, v)
        .map_err(|_| InstitutionEscrowError::invalid_field(field, "expected 64-char hex"))
}

fn check_hex64s(pairs: &[(&'static str, &str)]) -> Result<(), InstitutionEscrowError> {
    pairs.iter().try_for_each(|&(f, v)| check_hex64(f, v))
}

fn encode_cbor_checked<T: Serialize>(
    v: &T,
    check: impl FnOnce() -> Result<(), InstitutionEscrowError>,
) -> Result<Vec<u8>, InstitutionEscrowError> {
    check()?;
    to_canonical_cbor(v).map_err(|e| InstitutionEscrowError::codec(format!("cbor encode: {e:?}")))
}

fn decode_cbor_checked<T: DeserializeOwned>(
    bytes: &[u8],
    reencode: impl FnOnce(&T) -> Result<Vec<u8>, InstitutionEscrowError>,
) -> Result<T, InstitutionEscrowError> {
    let v: T = serde_cbor::from_slice(bytes)
        .map_err(|e| InstitutionEscrowError::codec(format!("cbor decode: {e}")))?;
    if reencode(&v)? != bytes {
        return Err(InstitutionEscrowError::codec("non-canonical CBOR"));
    }
    Ok(v)
}

fn take_len_prefixed<'a>(
    rest: &'a str,
    label: &'static str,
) -> Result<(&'a str, &'a str), InstitutionEscrowError> {
    let (len_s, after) = rest
        .split_once(':')
        .ok_or_else(|| InstitutionEscrowError::codec(label))?;
    if len_s.is_empty()
        || (len_s.len() > 1 && len_s.starts_with('0'))
        || !len_s.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(InstitutionEscrowError::codec(label));
    }
    let n: usize = len_s
        .parse()
        .map_err(|_| InstitutionEscrowError::codec(label))?;
    if n > MAX_ESCROW_IDENTIFIER_BYTES || after.len() <= n || !after.is_char_boundary(n) {
        return Err(InstitutionEscrowError::codec(label));
    }
    let tail = after[n..]
        .strip_prefix(':')
        .ok_or_else(|| InstitutionEscrowError::codec(label))?;
    Ok((&after[..n], tail))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sc32InstitutionClassV1 {
    Governance,
    War,
    EconomicContract,
    Alliance,
}

impl Sc32InstitutionClassV1 {
    pub const ALL: [Self; 4] = [
        Self::Governance,
        Self::War,
        Self::EconomicContract,
        Self::Alliance,
    ];
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Governance => "governance",
            Self::War => "war",
            Self::EconomicContract => "economic_contract",
            Self::Alliance => "alliance",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sc32ClassificationDispositionV1 {
    KernelKeep,
    Defer,
    CompatibilityKeep,
}

impl Sc32ClassificationDispositionV1 {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::KernelKeep => "kernel_keep",
            Self::Defer => "defer",
            Self::CompatibilityKeep => "compatibility_keep",
        }
    }
}

pub const fn sc32_authoritative_disposition(
    class: Sc32InstitutionClassV1,
) -> Sc32ClassificationDispositionV1 {
    match class {
        Sc32InstitutionClassV1::Governance => Sc32ClassificationDispositionV1::KernelKeep,
        Sc32InstitutionClassV1::War => Sc32ClassificationDispositionV1::Defer,
        Sc32InstitutionClassV1::EconomicContract | Sc32InstitutionClassV1::Alliance => {
            Sc32ClassificationDispositionV1::CompatibilityKeep
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sc32PilotKindV1 {
    EconomicContract,
    Alliance,
}

impl Sc32PilotKindV1 {
    pub const fn institution_class(self) -> Sc32InstitutionClassV1 {
        match self {
            Self::EconomicContract => Sc32InstitutionClassV1::EconomicContract,
            Self::Alliance => Sc32InstitutionClassV1::Alliance,
        }
    }
    pub const fn unchosen_peer_class(self) -> Sc32InstitutionClassV1 {
        match self {
            Self::EconomicContract => Sc32InstitutionClassV1::Alliance,
            Self::Alliance => Sc32InstitutionClassV1::EconomicContract,
        }
    }
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::EconomicContract => "economic_contract",
            Self::Alliance => "alliance",
        }
    }
    pub fn try_from_institution_class(
        class: Sc32InstitutionClassV1,
    ) -> Result<Self, InstitutionEscrowError> {
        match class {
            Sc32InstitutionClassV1::EconomicContract => Ok(Self::EconomicContract),
            Sc32InstitutionClassV1::Alliance => Ok(Self::Alliance),
            _ => Err(InstitutionEscrowError::exclusivity(class.as_str())),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GovernedSc32PilotActivationV1 {
    pub pilot_kind: Sc32PilotKindV1,
    pub module_id: String,
    pub module_version: String,
    pub artifact_hash: String,
    pub manifest_hash: String,
    pub activation_epoch: u64,
    pub activated_at_height: u64,
    pub governance_proposal_id: u64,
    pub admission_frozen: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frozen_reason: Option<String>,
    pub updated_at_tick: WorldTime,
}

impl GovernedSc32PilotActivationV1 {
    pub fn validate(&self) -> Result<(), InstitutionEscrowError> {
        check_ids(&[
            ("module_id", &self.module_id),
            ("module_version", &self.module_version),
        ])?;
        check_hex64s(&[
            ("artifact_hash", &self.artifact_hash),
            ("manifest_hash", &self.manifest_hash),
        ])?;
        if self.activation_epoch == 0 || self.governance_proposal_id == 0 {
            return Err(InstitutionEscrowError::invalid_field(
                "activation_epoch",
                ">= 1",
            ));
        }
        if let Some(r) = &self.frozen_reason {
            check_id("frozen_reason", r)?;
            if !self.admission_frozen {
                return Err(InstitutionEscrowError::invalid_field(
                    "frozen_reason",
                    "unfrozen",
                ));
            }
        }
        Ok(())
    }
    pub fn effective_disposition_str(&self, class: Sc32InstitutionClassV1) -> &'static str {
        if class == self.pilot_kind.institution_class() {
            "module_candidate"
        } else {
            sc32_authoritative_disposition(class).as_str()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleInstanceCommandTargetV1 {
    pub world_id: String,
    pub module_id: String,
    pub module_version: String,
    pub instance_id: String,
    pub artifact_hash: String,
    pub manifest_hash: String,
    pub activation_epoch: u64,
}

impl ModuleInstanceCommandTargetV1 {
    pub fn validate(&self) -> Result<(), InstitutionEscrowError> {
        check_ids(&[
            ("world_id", &self.world_id),
            ("module_id", &self.module_id),
            ("module_version", &self.module_version),
            ("instance_id", &self.instance_id),
        ])?;
        check_hex64s(&[
            ("artifact_hash", &self.artifact_hash),
            ("manifest_hash", &self.manifest_hash),
        ])?;
        if self.activation_epoch == 0 {
            return Err(InstitutionEscrowError::invalid_field(
                "activation_epoch",
                ">= 1",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EscrowHoldKeyV1 {
    pub instance_id: String,
    pub escrow_slot_id: String,
}

impl EscrowHoldKeyV1 {
    pub fn new(
        instance_id: impl Into<String>,
        escrow_slot_id: impl Into<String>,
    ) -> Result<Self, InstitutionEscrowError> {
        let k = Self {
            instance_id: instance_id.into(),
            escrow_slot_id: escrow_slot_id.into(),
        };
        k.validate()?;
        Ok(k)
    }
    pub fn validate(&self) -> Result<(), InstitutionEscrowError> {
        check_ids(&[
            ("instance_id", &self.instance_id),
            ("escrow_slot_id", &self.escrow_slot_id),
        ])
    }
    pub fn encode_length_prefixed_bytes(&self) -> Result<Vec<u8>, InstitutionEscrowError> {
        self.validate()?;
        let mut out = Vec::with_capacity(16 + self.instance_id.len() + self.escrow_slot_id.len());
        for s in [&self.instance_id, &self.escrow_slot_id] {
            out.extend_from_slice(&(s.len() as u64).to_be_bytes());
            out.extend_from_slice(s.as_bytes());
        }
        Ok(out)
    }
    pub fn to_framed_string(&self) -> String {
        format!(
            "{ESCROW_HOLD_KEY_PREFIX_V1}:{}:{}:{}",
            self.instance_id.len(),
            self.instance_id,
            self.escrow_slot_id
        )
    }
    pub fn from_framed_str(encoded: &str) -> Result<Self, InstitutionEscrowError> {
        let rest = encoded
            .strip_prefix(ESCROW_HOLD_KEY_PREFIX_V1)
            .and_then(|s| s.strip_prefix(':'))
            .ok_or_else(|| InstitutionEscrowError::codec("o7escrow1 prefix"))?;
        let (inst, slot) = take_len_prefixed(rest, "instance_id")?;
        Self::new(inst, slot)
    }
}

impl Serialize for EscrowHoldKeyV1 {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_framed_string())
    }
}
impl<'de> Deserialize<'de> for EscrowHoldKeyV1 {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Self::from_framed_str(&String::deserialize(d)?).map_err(de::Error::custom)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EscrowOperationKindV1 {
    Hold,
    Release,
    Settle,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum EscrowAccountEndpointV1 {
    Agent(String),
    EscrowSlot(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EscrowLegV1 {
    pub account_id: String,
    pub resource_kind: ResourceKind,
    pub delta: i64,
}

impl EscrowLegV1 {
    pub fn parse_endpoint(&self) -> Result<EscrowAccountEndpointV1, InstitutionEscrowError> {
        check_id("account_id", &self.account_id)?;
        if let Some(a) = self.account_id.strip_prefix("agent:") {
            check_id("agent_id", a)?;
            Ok(EscrowAccountEndpointV1::Agent(a.to_string()))
        } else if let Some(s) = self.account_id.strip_prefix("escrow:") {
            check_id("escrow_slot_id", s)?;
            Ok(EscrowAccountEndpointV1::EscrowSlot(s.to_string()))
        } else {
            Err(InstitutionEscrowError::invalid_field(
                "account_id",
                "prefix",
            ))
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EscrowHoldEffectIntentV1 {
    pub instance_id: String,
    pub escrow_slot_id: String,
    pub operation: EscrowOperationKindV1,
    pub legs: Vec<EscrowLegV1>,
    pub cap_slot: String,
}

impl EscrowHoldEffectIntentV1 {
    pub fn validate(&self) -> Result<(), InstitutionEscrowError> {
        check_ids(&[
            ("instance_id", &self.instance_id),
            ("escrow_slot_id", &self.escrow_slot_id),
            ("cap_slot", &self.cap_slot),
        ])?;
        if self.legs.is_empty() {
            return Err(InstitutionEscrowError::invalid_field("legs", "empty"));
        }
        if self.legs.len() > MAX_ESCROW_LEGS_PER_INTENT {
            return Err(InstitutionEscrowError::capacity("legs"));
        }
        let mut net_by_kind: BTreeMap<ResourceKind, i128> = BTreeMap::new();
        let (mut saw_slot, mut saw_agent) = (false, false);
        for leg in &self.legs {
            if leg.delta == 0 {
                return Err(InstitutionEscrowError::invalid_field("legs.delta", "zero"));
            }
            match leg.parse_endpoint()? {
                EscrowAccountEndpointV1::Agent(_) => {
                    saw_agent = true;
                    let bad = (self.operation == EscrowOperationKindV1::Hold && leg.delta > 0)
                        || (self.operation != EscrowOperationKindV1::Hold && leg.delta < 0);
                    if bad {
                        return Err(InstitutionEscrowError::conservation("agent polarity"));
                    }
                }
                EscrowAccountEndpointV1::EscrowSlot(slot_id) => {
                    if slot_id != self.escrow_slot_id {
                        return Err(InstitutionEscrowError::invalid_field("account_id", "slot"));
                    }
                    saw_slot = true;
                    let bad = (self.operation == EscrowOperationKindV1::Hold && leg.delta < 0)
                        || (self.operation != EscrowOperationKindV1::Hold && leg.delta > 0);
                    if bad {
                        return Err(InstitutionEscrowError::conservation("slot polarity"));
                    }
                }
            }
            *net_by_kind.entry(leg.resource_kind).or_insert(0) += i128::from(leg.delta);
        }
        if !saw_slot || !saw_agent {
            return Err(InstitutionEscrowError::invalid_field("legs", "endpoints"));
        }
        if net_by_kind.values().any(|&net| net != 0) {
            return Err(InstitutionEscrowError::conservation(
                "non-zero resource net",
            ));
        }
        Ok(())
    }
}

mod records;
pub use records::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sc32_four_class_freeze_and_pilot_conversion_preserve_exclusivity() {
        assert_eq!(
            sc32_authoritative_disposition(Sc32InstitutionClassV1::Governance),
            Sc32ClassificationDispositionV1::KernelKeep
        );
        assert_eq!(
            sc32_authoritative_disposition(Sc32InstitutionClassV1::War),
            Sc32ClassificationDispositionV1::Defer
        );
        for c in [
            Sc32InstitutionClassV1::EconomicContract,
            Sc32InstitutionClassV1::Alliance,
        ] {
            assert_eq!(
                sc32_authoritative_disposition(c),
                Sc32ClassificationDispositionV1::CompatibilityKeep
            );
        }
        for c in [
            Sc32InstitutionClassV1::Governance,
            Sc32InstitutionClassV1::War,
        ] {
            assert_eq!(
                Sc32PilotKindV1::try_from_institution_class(c)
                    .unwrap_err()
                    .reason_code(),
                REASON_PILOT_EXCLUSIVITY_VIOLATION
            );
        }
    }

    #[test]
    fn length_prefixed_escrow_and_operation_keys_prevent_delimiter_collisions() {
        let (k1, k2) = (
            EscrowHoldKeyV1::new("inst:a:1", "slot:x").unwrap(),
            EscrowHoldKeyV1::new("inst:a", "1:slot:x").unwrap(),
        );
        assert_ne!(
            k1.encode_length_prefixed_bytes(),
            k2.encode_length_prefixed_bytes()
        );
        assert_eq!(
            serde_json::from_str::<EscrowHoldKeyV1>(&serde_json::to_string(&k1).unwrap()).unwrap(),
            k1
        );
        let (op1, op2) = (
            CommandOperationKeyV1::new("w:1", "i:a", "s:7", "g:9", "n:1").unwrap(),
            CommandOperationKeyV1::new("w", "1:i:a", "s:7", "g:9", "n:1").unwrap(),
        );
        assert_ne!(op1.to_framed_string(), op2.to_framed_string());
        assert_eq!(
            serde_json::from_str::<CommandOperationKeyV1>(&serde_json::to_string(&op1).unwrap())
                .unwrap(),
            op1
        );
        assert!(EscrowHoldKeyV1::from_framed_str("o7escrow1:04:inst:slot").is_err());
        assert!(EscrowHoldKeyV1::from_framed_str("o7escrow1:+4:inst:slot").is_err());
    }

    #[test]
    fn escrow_intent_enforces_per_resource_net_zero_conservation_and_operation_polarity() {
        let leg = |a: &str, resource_kind, delta| EscrowLegV1 {
            account_id: a.into(),
            resource_kind,
            delta,
        };
        let ok = EscrowHoldEffectIntentV1 {
            instance_id: "inst-a".into(),
            escrow_slot_id: "d1".into(),
            operation: EscrowOperationKindV1::Hold,
            legs: vec![
                leg("agent:alice", ResourceKind::Electricity, -40),
                leg("escrow:d1", ResourceKind::Electricity, 40),
            ],
            cap_slot: "escrow_hold_slot".into(),
        };
        ok.validate().unwrap();
        let mut bad1 = ok.clone();
        bad1.legs[1].delta = 41;
        let mut bad2 = ok.clone();
        bad2.legs[1].resource_kind = ResourceKind::Data;
        let mut bad3 = ok.clone();
        bad3.operation = EscrowOperationKindV1::Release;
        let bad_smuggled_hold_transfer = EscrowHoldEffectIntentV1 {
            legs: vec![
                leg("agent:alice", ResourceKind::Electricity, -100),
                leg("agent:mallory", ResourceKind::Electricity, 90),
                leg("escrow:d1", ResourceKind::Electricity, 10),
            ],
            ..ok.clone()
        };
        let bad_smuggled_release_debit = EscrowHoldEffectIntentV1 {
            operation: EscrowOperationKindV1::Release,
            legs: vec![
                leg("escrow:d1", ResourceKind::Electricity, -10),
                leg("agent:alice", ResourceKind::Electricity, -90),
                leg("agent:mallory", ResourceKind::Electricity, 100),
            ],
            ..ok
        };
        for b in [
            bad1,
            bad2,
            bad3,
            bad_smuggled_hold_transfer,
            bad_smuggled_release_debit,
        ] {
            assert_eq!(
                b.validate().unwrap_err().reason_code(),
                REASON_ESCROW_CONSERVATION_VIOLATION
            );
        }
    }

    #[test]
    fn escrow_slot_and_receipt_canonical_cbor_and_journal_round_trip() {
        let slot = EscrowSlotRecordV1 {
            instance_id: "inst-a".into(),
            escrow_slot_id: "d1".into(),
            locked_resources: BTreeMap::from([(ResourceKind::Electricity, 40)]),
            authorized_parties: BTreeSet::from(["alice".into()]),
            created_at_tick: 3,
            updated_at_tick: 4,
            settled_operation_count: 1,
        };
        assert_eq!(
            EscrowSlotRecordV1::decode_canonical_cbor(&slot.encode_canonical_cbor().unwrap())
                .unwrap(),
            slot
        );
        let op = CommandOperationKeyV1::new("w", "inst-a", "alice", "g1", "n1").unwrap();
        let h = "c".repeat(64);
        let rcpt = InstitutionExecutionReceiptV1 {
            execution_receipt_id: derive_institution_execution_receipt_id_v1(&op, &h).unwrap(),
            authorization_receipt_id: "authz-1".into(),
            operation_key: op,
            target: ModuleInstanceCommandTargetV1 {
                world_id: "w".into(),
                module_id: "m".into(),
                module_version: "1.0.0".into(),
                instance_id: "inst-a".into(),
                artifact_hash: "a".repeat(64),
                manifest_hash: "b".repeat(64),
                activation_epoch: 1,
            },
            command_namespace: "ns".into(),
            command_name: "cmd".into(),
            input_hash: h,
            disposition: "committed".into(),
            pre_state_root: "d".repeat(64),
            post_state_root: "e".repeat(64),
            budget_before: 10,
            budget_after: 9,
            resource_fees: BTreeMap::new(),
            escrow_digest: derive_escrow_updates_digest_v1(std::slice::from_ref(&slot)).unwrap(),
            outbox_effect_ids: vec!["f".repeat(64)],
            committed_at_tick: 4,
        };
        assert_eq!(
            InstitutionExecutionReceiptV1::decode_canonical_cbor(
                &rcpt.encode_canonical_cbor().unwrap()
            )
            .unwrap(),
            rcpt
        );
        let ev = InstitutionJournalEventV1::CommandSettled {
            receipt: Box::new(rcpt),
            escrow_updates: vec![slot],
            agent_escrow_deltas: Vec::new(),
        };
        assert_eq!(
            InstitutionJournalEventV1::from_capability_authorization_event(
                &ev.to_capability_authorization_event().unwrap()
            )
            .unwrap(),
            ev
        );
    }
}
