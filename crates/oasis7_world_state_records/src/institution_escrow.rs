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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EscrowSlotRecordV1 {
    pub instance_id: String,
    pub escrow_slot_id: String,
    pub locked_resources: BTreeMap<ResourceKind, i64>,
    pub authorized_parties: BTreeSet<String>,
    pub created_at_tick: WorldTime,
    pub updated_at_tick: WorldTime,
    pub settled_operation_count: u64,
}

impl EscrowSlotRecordV1 {
    pub fn key(&self) -> EscrowHoldKeyV1 {
        EscrowHoldKeyV1 {
            instance_id: self.instance_id.clone(),
            escrow_slot_id: self.escrow_slot_id.clone(),
        }
    }
    pub fn is_drained(&self) -> bool {
        self.locked_resources.values().all(|&v| v == 0)
    }
    pub fn validate(&self) -> Result<(), InstitutionEscrowError> {
        self.key().validate()?;
        if self.authorized_parties.is_empty() {
            return Err(InstitutionEscrowError::invalid_field(
                "authorized_parties",
                "empty",
            ));
        }
        if self.authorized_parties.len() > MAX_ESCROW_AUTHORIZED_PARTIES {
            return Err(InstitutionEscrowError::capacity("authorized_parties"));
        }
        for p in &self.authorized_parties {
            check_id("authorized_party", p)?;
        }
        if self.locked_resources.values().any(|&v| v < 0) {
            return Err(InstitutionEscrowError::insufficient_balance(
                "negative locked",
            ));
        }
        if self.updated_at_tick < self.created_at_tick {
            return Err(InstitutionEscrowError::invalid_field(
                "updated_at_tick",
                "order",
            ));
        }
        Ok(())
    }
    pub fn encode_canonical_cbor(&self) -> Result<Vec<u8>, InstitutionEscrowError> {
        encode_cbor_checked(self, || self.validate())
    }
    pub fn decode_canonical_cbor(bytes: &[u8]) -> Result<Self, InstitutionEscrowError> {
        decode_cbor_checked(bytes, Self::encode_canonical_cbor)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CommandOperationKeyV1 {
    pub world_id: String,
    pub instance_id: String,
    pub subject_id: String,
    pub grant_id: String,
    pub operation_nonce: String,
}

impl CommandOperationKeyV1 {
    pub fn new(
        world_id: impl Into<String>,
        instance_id: impl Into<String>,
        subject_id: impl Into<String>,
        grant_id: impl Into<String>,
        operation_nonce: impl Into<String>,
    ) -> Result<Self, InstitutionEscrowError> {
        let k = Self {
            world_id: world_id.into(),
            instance_id: instance_id.into(),
            subject_id: subject_id.into(),
            grant_id: grant_id.into(),
            operation_nonce: operation_nonce.into(),
        };
        k.validate()?;
        Ok(k)
    }
    pub fn validate(&self) -> Result<(), InstitutionEscrowError> {
        check_ids(&[
            ("world_id", &self.world_id),
            ("instance_id", &self.instance_id),
            ("subject_id", &self.subject_id),
            ("grant_id", &self.grant_id),
            ("operation_nonce", &self.operation_nonce),
        ])
    }
    pub fn to_framed_string(&self) -> String {
        format!(
            "{COMMAND_OPERATION_KEY_PREFIX_V1}:{}:{}:{}:{}:{}:{}:{}:{}:{}",
            self.world_id.len(),
            self.world_id,
            self.instance_id.len(),
            self.instance_id,
            self.subject_id.len(),
            self.subject_id,
            self.grant_id.len(),
            self.grant_id,
            self.operation_nonce
        )
    }
    pub fn from_framed_str(encoded: &str) -> Result<Self, InstitutionEscrowError> {
        let rest = encoded
            .strip_prefix(COMMAND_OPERATION_KEY_PREFIX_V1)
            .and_then(|s| s.strip_prefix(':'))
            .ok_or_else(|| InstitutionEscrowError::codec("o7opkey1 prefix"))?;
        let (w, rest) = take_len_prefixed(rest, "world_id")?;
        let (i, rest) = take_len_prefixed(rest, "instance_id")?;
        let (sub, rest) = take_len_prefixed(rest, "subject_id")?;
        let (g, n) = take_len_prefixed(rest, "grant_id")?;
        Self::new(w, i, sub, g, n)
    }
}

impl Serialize for CommandOperationKeyV1 {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_framed_string())
    }
}
impl<'de> Deserialize<'de> for CommandOperationKeyV1 {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Self::from_framed_str(&String::deserialize(d)?).map_err(de::Error::custom)
    }
}

pub fn derive_institution_execution_receipt_id_v1(
    operation_key: &CommandOperationKeyV1,
    input_hash: &str,
) -> Result<String, InstitutionEscrowError> {
    operation_key.validate()?;
    check_hex64("input_hash", input_hash)?;
    let mut h = blake3::Hasher::new();
    h.update(INSTITUTION_EXECUTION_RECEIPT_DOMAIN_V1.as_bytes());
    let framed = operation_key.to_framed_string();
    h.update(&(framed.len() as u64).to_be_bytes());
    h.update(framed.as_bytes());
    h.update(input_hash.as_bytes());
    Ok(format!("inst-rcpt-{}", h.finalize().to_hex()))
}

pub fn derive_escrow_updates_digest_v1(
    updates: &[EscrowSlotRecordV1],
) -> Result<String, InstitutionEscrowError> {
    let mut h = blake3::Hasher::new();
    h.update(INSTITUTION_ESCROW_DIGEST_DOMAIN_V1.as_bytes());
    h.update(&(updates.len() as u64).to_be_bytes());
    for slot in updates {
        let cbor = slot.encode_canonical_cbor()?;
        h.update(&(cbor.len() as u64).to_be_bytes());
        h.update(&cbor);
    }
    Ok(h.finalize().to_hex().to_string())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstitutionExecutionReceiptV1 {
    pub execution_receipt_id: String,
    pub authorization_receipt_id: String,
    pub operation_key: CommandOperationKeyV1,
    pub target: ModuleInstanceCommandTargetV1,
    pub command_namespace: String,
    pub command_name: String,
    pub input_hash: String,
    pub disposition: String,
    pub pre_state_root: String,
    pub post_state_root: String,
    pub budget_before: i64,
    pub budget_after: i64,
    pub resource_fees: BTreeMap<ResourceKind, i64>,
    pub escrow_digest: String,
    pub outbox_effect_ids: Vec<String>,
    pub committed_at_tick: WorldTime,
}

impl InstitutionExecutionReceiptV1 {
    pub fn validate(&self) -> Result<(), InstitutionEscrowError> {
        check_ids(&[
            ("execution_receipt_id", &self.execution_receipt_id),
            ("authorization_receipt_id", &self.authorization_receipt_id),
            ("command_namespace", &self.command_namespace),
            ("command_name", &self.command_name),
        ])?;
        self.operation_key.validate()?;
        self.target.validate()?;
        if self.operation_key.world_id != self.target.world_id
            || self.operation_key.instance_id != self.target.instance_id
        {
            return Err(InstitutionEscrowError::target_mismatch(
                "operation_key != target",
            ));
        }
        check_hex64s(&[
            ("input_hash", &self.input_hash),
            ("pre_state_root", &self.pre_state_root),
            ("post_state_root", &self.post_state_root),
            ("escrow_digest", &self.escrow_digest),
        ])?;
        if self.execution_receipt_id
            != derive_institution_execution_receipt_id_v1(&self.operation_key, &self.input_hash)?
        {
            return Err(InstitutionEscrowError::invalid_field(
                "execution_receipt_id",
                "hash",
            ));
        }
        if !matches!(self.disposition.as_str(), "committed" | "idempotent") {
            return Err(InstitutionEscrowError::invalid_field(
                "disposition",
                "unknown",
            ));
        }
        if self.budget_before < 0 || self.budget_after < 0 || self.budget_after > self.budget_before
        {
            return Err(InstitutionEscrowError::invalid_field(
                "budget_after",
                "bounds",
            ));
        }
        if self.resource_fees.values().any(|&f| f < 0) {
            return Err(InstitutionEscrowError::invalid_field(
                "resource_fees",
                "negative",
            ));
        }
        for id in &self.outbox_effect_ids {
            check_hex64("outbox_effect_id", id)?;
        }
        Ok(())
    }
    pub fn as_idempotent_view(&self) -> Self {
        let mut copy = self.clone();
        copy.disposition = "idempotent".to_string();
        copy
    }
    pub fn encode_canonical_cbor(&self) -> Result<Vec<u8>, InstitutionEscrowError> {
        encode_cbor_checked(self, || self.validate())
    }
    pub fn decode_canonical_cbor(bytes: &[u8]) -> Result<Self, InstitutionEscrowError> {
        decode_cbor_checked(bytes, Self::encode_canonical_cbor)
    }
    pub fn canonical_digest_hex(&self) -> Result<String, InstitutionEscrowError> {
        Ok(blake3::hash(&self.encode_canonical_cbor()?)
            .to_hex()
            .to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentEscrowResourceDeltaV1 {
    pub agent_id: String,
    pub resource_kind: ResourceKind,
    pub delta: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event_kind", rename_all = "snake_case")]
pub enum InstitutionJournalEventV1 {
    PilotActivated {
        activation: GovernedSc32PilotActivationV1,
    },
    PilotFreezeUpdated {
        admission_frozen: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        frozen_reason: Option<String>,
        updated_at_tick: WorldTime,
    },
    CommandSettled {
        receipt: Box<InstitutionExecutionReceiptV1>,
        escrow_updates: Vec<EscrowSlotRecordV1>,
        agent_escrow_deltas: Vec<AgentEscrowResourceDeltaV1>,
    },
}

impl InstitutionJournalEventV1 {
    pub fn journal_key(&self) -> &'static str {
        match self {
            Self::PilotActivated { .. } => INSTITUTION_MIGRATION_JOURNAL_PILOT_ACTIVATED_KEY_V1,
            Self::PilotFreezeUpdated { .. } => {
                INSTITUTION_MIGRATION_JOURNAL_PILOT_FREEZE_UPDATED_KEY_V1
            }
            Self::CommandSettled { .. } => INSTITUTION_MIGRATION_JOURNAL_COMMAND_SETTLED_KEY_V1,
        }
    }
    pub fn to_capability_authorization_event(
        &self,
    ) -> Result<CapabilityAuthorizationEvent, InstitutionEscrowError> {
        let record = serde_json::to_value(self)
            .map_err(|e| InstitutionEscrowError::codec(format!("encode journal: {e}")))?;
        Ok(CapabilityAuthorizationEvent::WorldServiceIntentRecorded {
            key: self.journal_key().to_string(),
            record,
        })
    }
    pub fn from_capability_authorization_event(
        event: &CapabilityAuthorizationEvent,
    ) -> Result<Self, InstitutionEscrowError> {
        let CapabilityAuthorizationEvent::WorldServiceIntentRecorded { key, record } = event else {
            return Err(InstitutionEscrowError::codec(
                "expected WorldServiceIntentRecorded",
            ));
        };
        if !is_institution_migration_journal_key(key) {
            return Err(InstitutionEscrowError::codec("unexpected journal key"));
        }
        let decoded: Self = serde_json::from_value(record.clone())
            .map_err(|e| InstitutionEscrowError::codec(format!("decode journal: {e}")))?;
        if decoded.journal_key() != key {
            return Err(InstitutionEscrowError::codec("journal key mismatch"));
        }
        Ok(decoded)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstitutionMigrationReportV1 {
    pub contract_id: String,
    pub pilot_kind: Sc32PilotKindV1,
    pub governance_authority_preempted: bool,
    pub classification_matrix: BTreeMap<String, String>,
    pub manifest_digest: String,
    pub artifact_digest: String,
    pub input_root: String,
    pub execution_receipt_digests: Vec<String>,
    pub dual_instance_isolation_digest: String,
    pub budget_audit_digest: String,
    pub escrow_conservation_digest: String,
    pub outbox_recovery_digest: String,
    pub snapshot_replay_root: String,
    pub legacy_conformance_digest: String,
    pub report_bundle_digest: String,
}

impl InstitutionMigrationReportV1 {
    pub fn compute_expected_bundle_digest(&self) -> Result<String, InstitutionEscrowError> {
        let mut norm = self.clone();
        norm.report_bundle_digest.clear();
        let cbor = to_canonical_cbor(&norm)
            .map_err(|e| InstitutionEscrowError::codec(format!("report cbor: {e:?}")))?;
        Ok(sha256_hex(&cbor))
    }
    pub fn finalize_bundle_digest(&mut self) -> Result<(), InstitutionEscrowError> {
        self.report_bundle_digest = self.compute_expected_bundle_digest()?;
        self.validate()
    }
    pub fn validate(&self) -> Result<(), InstitutionEscrowError> {
        if self.contract_id != INSTITUTION_MIGRATION_CONTRACT_ID_V1 {
            return Err(InstitutionEscrowError::invalid_field(
                "contract_id",
                "mismatch",
            ));
        }
        if self.governance_authority_preempted {
            return Err(InstitutionEscrowError::exclusivity("governance preempted"));
        }
        if self.classification_matrix.len() != Sc32InstitutionClassV1::ALL.len() {
            return Err(InstitutionEscrowError::invalid_field(
                "classification_matrix",
                "expected 4 SC-32 classes",
            ));
        }
        for class in Sc32InstitutionClassV1::ALL {
            let expected = if class == self.pilot_kind.institution_class() {
                "module_candidate"
            } else {
                sc32_authoritative_disposition(class).as_str()
            };
            if self
                .classification_matrix
                .get(class.as_str())
                .map(String::as_str)
                != Some(expected)
            {
                return Err(InstitutionEscrowError::exclusivity(format!(
                    "classification_matrix `{}` != `{expected}`",
                    class.as_str()
                )));
            }
        }
        check_hex64s(&[
            ("manifest_digest", &self.manifest_digest),
            ("artifact_digest", &self.artifact_digest),
            ("input_root", &self.input_root),
            (
                "dual_instance_isolation_digest",
                &self.dual_instance_isolation_digest,
            ),
            ("budget_audit_digest", &self.budget_audit_digest),
            (
                "escrow_conservation_digest",
                &self.escrow_conservation_digest,
            ),
            ("outbox_recovery_digest", &self.outbox_recovery_digest),
            ("snapshot_replay_root", &self.snapshot_replay_root),
            ("legacy_conformance_digest", &self.legacy_conformance_digest),
            ("report_bundle_digest", &self.report_bundle_digest),
        ])?;
        if self.execution_receipt_digests.is_empty() {
            return Err(InstitutionEscrowError::invalid_field("receipts", "empty"));
        }
        for d in &self.execution_receipt_digests {
            check_hex64("execution_receipt_digest", d)?;
        }
        if self.report_bundle_digest != self.compute_expected_bundle_digest()? {
            return Err(InstitutionEscrowError::invalid_field(
                "report_bundle_digest",
                "hash",
            ));
        }
        Ok(())
    }
}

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
