use super::*;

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
