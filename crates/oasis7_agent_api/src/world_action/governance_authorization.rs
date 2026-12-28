//! Transport-independent authorization for formal validator governance.
use super::Action;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The signer set and threshold are always resolved from committed policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GovernanceAuthorizationV1 {
    pub schema_version: u16,
    pub world_id: String,
    pub chain_id: String,
    pub genesis_digest: String,
    pub parent_position: u64,
    pub parent_record_id: String,
    pub parent_state_root: String,
    pub policy_digest: String,
    pub controller_account_id: String,
    pub nonce: u64,
    pub valid_from_position: u64,
    pub valid_through_position: u64,
    #[serde(deserialize_with = "unique_signatures")]
    pub signatures: BTreeMap<String, String>,
}

/// Structural bound only; not signature verification or execution authority.
pub const GOVERNANCE_SIGNATURE_LIMIT: usize = 32;

/// Shared owner rule for Serde and the budgeted seed. The caller must charge
/// its actual map lookup/insert work and allocation. Seed integration: #8335.
pub fn governance_signature_slot_allowed(existing: usize, duplicate: bool) -> bool {
    existing < GOVERNANCE_SIGNATURE_LIMIT && !duplicate
}

fn unique_signatures<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<BTreeMap<String, String>, D::Error> {
    struct Signatures;
    impl<'de> serde::de::Visitor<'de> for Signatures {
        type Value = BTreeMap<String, String>;
        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("at most 32 unique governance signer signatures")
        }
        fn visit_map<M: serde::de::MapAccess<'de>>(
            self,
            mut map: M,
        ) -> Result<Self::Value, M::Error> {
            let mut signatures = BTreeMap::new();
            while let Some((public, signature)) = map.next_entry::<String, String>()? {
                if !governance_signature_slot_allowed(
                    signatures.len(),
                    signatures.contains_key(&public),
                ) {
                    return Err(serde::de::Error::custom(
                        "duplicate or excessive governance signer",
                    ));
                }
                signatures.insert(public, signature);
            }
            Ok(signatures)
        }
    }
    deserializer.deserialize_map(Signatures)
}

/// Replay retains the exact signed input alongside its deterministic effect.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GovernanceAuthorizedActionV1 {
    pub action: Box<Action>,
    pub authorization: GovernanceAuthorizationV1,
}

pub fn governance_validator_admission_controller(action: &Action) -> Option<&str> {
    match action {
        Action::SubmitGovernanceValidatorAdmission {
            controller_account_id,
            ..
        }
        | Action::ApproveGovernanceValidatorAdmission {
            controller_account_id,
            ..
        }
        | Action::ActivateGovernanceValidatorAdmission {
            controller_account_id,
            ..
        }
        | Action::RevokeGovernanceValidatorAdmission {
            controller_account_id,
            ..
        }
        | Action::RotateGovernanceBootstrapFinalityKeyV1 {
            controller_account_id,
            ..
        }
        | Action::RotateGovernanceValidatorFinalityKeyV1 {
            controller_account_id,
            ..
        } => Some(controller_account_id),
        _ => None,
    }
}

pub fn governance_validator_admission_auth_required(action: &Action) -> bool {
    governance_validator_admission_controller(action).is_some()
}

fn lower_hex(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (97..=102).contains(&byte))
}

impl GovernanceAuthorizationV1 {
    /// Compare only the unsigned context. This checks no signatures and
    /// grants no authority; callers still perform the original validation.
    /// Exhaustive patterns keep new context fields from being silently ignored.
    pub fn same_unsigned_context(&self, other: &Self) -> bool {
        let Self {
            schema_version,
            world_id,
            chain_id,
            genesis_digest,
            parent_position,
            parent_record_id,
            parent_state_root,
            policy_digest,
            controller_account_id,
            nonce,
            valid_from_position,
            valid_through_position,
            signatures: _,
        } = self;
        let Self {
            schema_version: other_schema_version,
            world_id: other_world_id,
            chain_id: other_chain_id,
            genesis_digest: other_genesis_digest,
            parent_position: other_parent_position,
            parent_record_id: other_parent_record_id,
            parent_state_root: other_parent_state_root,
            policy_digest: other_policy_digest,
            controller_account_id: other_controller_account_id,
            nonce: other_nonce,
            valid_from_position: other_valid_from_position,
            valid_through_position: other_valid_through_position,
            signatures: _,
        } = other;
        schema_version == other_schema_version
            && world_id == other_world_id
            && chain_id == other_chain_id
            && genesis_digest == other_genesis_digest
            && parent_position == other_parent_position
            && parent_record_id == other_parent_record_id
            && parent_state_root == other_parent_state_root
            && policy_digest == other_policy_digest
            && controller_account_id == other_controller_account_id
            && nonce == other_nonce
            && valid_from_position == other_valid_from_position
            && valid_through_position == other_valid_through_position
    }
    /// Validate bounded wire structure; cryptographic authority belongs to World.
    pub fn validate(&self) -> Result<(), String> {
        if self.schema_version != 1 {
            return Err("unsupported governance authorization version".into());
        }
        for value in [&self.world_id, &self.chain_id, &self.controller_account_id] {
            if value.is_empty() || value.len() > 256 || value.trim() != value {
                return Err("invalid governance authorization identity bounds".into());
            }
        }
        for value in [
            &self.genesis_digest,
            &self.parent_record_id,
            &self.parent_state_root,
            &self.policy_digest,
        ] {
            if !lower_hex(value, 64) {
                return Err("invalid governance authorization digest".into());
            }
        }
        if self.nonce == 0
            || self.parent_position == u64::MAX
            || self.valid_from_position == 0
            || self.valid_from_position > self.valid_through_position
        {
            return Err("invalid governance authorization nonce or position range".into());
        }
        if self.signatures.len() > GOVERNANCE_SIGNATURE_LIMIT {
            return Err("governance authorization signer bound exceeded".into());
        }
        for (key, signature) in &self.signatures {
            if !lower_hex(key, 64) || !lower_hex(signature, 128) {
                return Err("invalid governance authorization signature encoding".into());
            }
        }
        Ok(())
    }

    /// Fixed tuple encoding includes every action field and excludes signatures.
    pub fn signing_bytes(&self, action: &Action) -> Result<Vec<u8>, String> {
        self.validate()?;
        if let Some(controller) = governance_validator_admission_controller(action) {
            if controller != self.controller_account_id {
                return Err("governance authorization controller/action mismatch".into());
            }
        } else if !matches!(action, Action::UpdateMainTokenPolicy { .. }) {
            return Err("unsupported governance authorization action".into());
        }
        if let Action::RotateGovernanceValidatorFinalityKeyV1 {
            body,
            old_key_proof,
            new_key_proof,
            ..
        } = action
        {
            body.validate_authorization(self)?;
            old_key_proof
                .validate_for(body, super::FinalityKeyRotationRoleV1::OldKeyAuthorization)?;
            new_key_proof.validate_for(body, super::FinalityKeyRotationRoleV1::NewKeyPossession)?;
        }
        if let Action::RotateGovernanceBootstrapFinalityKeyV1 {
            body,
            old_key_proof,
            new_key_proof,
            ..
        } = action
        {
            body.validate_authorization(self)?;
            old_key_proof.validate_for(
                body,
                super::BootstrapFinalityKeyRotationRoleV1::OldKeyAuthorization,
            )?;
            new_key_proof.validate_for(
                body,
                super::BootstrapFinalityKeyRotationRoleV1::NewKeyPossession,
            )?;
        }
        serde_cbor::to_vec(&(
            "oasis7.governance.authorization.v1",
            self.schema_version,
            &self.world_id,
            &self.chain_id,
            &self.genesis_digest,
            self.parent_position,
            &self.parent_record_id,
            &self.parent_state_root,
            &self.policy_digest,
            &self.controller_account_id,
            self.nonce,
            self.valid_from_position,
            self.valid_through_position,
            action,
        ))
        .map_err(|error| format!("governance authorization encoding failed: {error}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (GovernanceAuthorizationV1, Action) {
        (
            GovernanceAuthorizationV1 {
                schema_version: 1,
                world_id: "w".into(),
                chain_id: "c".into(),
                genesis_digest: "0".repeat(64),
                parent_position: 1,
                parent_record_id: "1".repeat(64),
                parent_state_root: "2".repeat(64),
                policy_digest: "3".repeat(64),
                controller_account_id: "a".into(),
                nonce: 1,
                valid_from_position: 2,
                valid_through_position: 3,
                signatures: BTreeMap::new(),
            },
            Action::ApproveGovernanceValidatorAdmission {
                controller_account_id: "a".into(),
                candidate_id: "b".into(),
            },
        )
    }

    #[test]
    fn canonical_vector_and_signature_independence() {
        let (mut proof, action) = fixture();
        // Independent CBOR framing: array(14), text(domain), fixed scalar/text
        // fields, then adjacent-tagged Action map and its two field map.
        let mut expected = vec![0x8e, 0x78, 34];
        expected.extend_from_slice(b"oasis7.governance.authorization.v1");
        expected.extend_from_slice(&[1, 0x61, 119, 0x61, 99]);
        for (index, byte) in [48, 49, 50, 51].into_iter().enumerate() {
            if index == 1 {
                expected.push(1);
            }
            expected.extend_from_slice(&[0x78, 64]);
            expected.extend(std::iter::repeat_n(byte, 64));
        }
        expected.extend_from_slice(&[0x61, 97, 1, 2, 3, 0xa2, 0x64, 116, 121, 112, 101, 0x78, 35]);
        expected.extend_from_slice(b"ApproveGovernanceValidatorAdmission");
        expected.extend_from_slice(&[0x64, b'd', b'a', b't', b'a', 0xa2, 0x75]);
        expected.extend_from_slice(b"controller_account_id");
        expected.extend_from_slice(&[0x61, 97, 0x6c]);
        expected.extend_from_slice(b"candidate_id");
        expected.extend_from_slice(&[0x61, 98]);
        assert_eq!(proof.signing_bytes(&action).unwrap(), expected);
        proof.signatures.insert("a".repeat(64), "b".repeat(128));
        assert_eq!(proof.signing_bytes(&action).unwrap(), expected);
        let changed = Action::ApproveGovernanceValidatorAdmission {
            controller_account_id: "a".into(),
            candidate_id: "changed".into(),
        };
        assert_ne!(proof.signing_bytes(&changed).unwrap(), expected);
    }

    #[test]
    fn rejects_noncanonical_and_unbounded_fields() {
        let (mut proof, action) = fixture();
        proof.signatures.insert("A".repeat(64), "b".repeat(128));
        assert!(proof.signing_bytes(&action).is_err());
        proof.signatures.clear();
        proof.nonce = 0;
        assert!(proof.validate().is_err());
        proof.nonce = 1;
        proof.valid_through_position = 1;
        assert!(proof.validate().is_err());
    }

    #[test]
    fn signature_slot_rule_matches_historical_boundary_and_serde() {
        let (mut proof, _) = fixture();
        assert_eq!(GOVERNANCE_SIGNATURE_LIMIT, 32);
        for existing in [0, 31, 32, 33, usize::MAX] {
            for duplicate in [false, true] {
                assert_eq!(
                    governance_signature_slot_allowed(existing, duplicate),
                    existing < 32 && !duplicate
                );
            }
        }
        for index in 0..32 {
            proof
                .signatures
                .insert(format!("{index:064x}"), "b".repeat(128));
        }
        let exact = serde_json::to_string(&proof).unwrap();
        assert_eq!(
            serde_json::from_str::<GovernanceAuthorizationV1>(&exact)
                .unwrap()
                .signatures,
            proof.signatures
        );
        proof
            .signatures
            .insert(format!("{:064x}", 32), "c".repeat(128));
        let excessive = serde_json::to_string(&proof).unwrap();
        assert!(
            serde_json::from_str::<GovernanceAuthorizationV1>(&excessive)
                .unwrap_err()
                .to_string()
                .contains("excessive")
        );
    }

    #[test]
    fn duplicate_wire_signers_are_rejected_before_map_deduplication() {
        let (proof, _) = fixture();
        let encoded = serde_json::to_string(&proof).unwrap();
        let duplicate = format!(
            "\"signatures\":{{\"{}\":\"{}\",\"{}\":\"{}\"}}",
            "a".repeat(64),
            "b".repeat(128),
            "a".repeat(64),
            "c".repeat(128)
        );
        let encoded = encoded.replace("\"signatures\":{}", &duplicate);
        assert!(
            serde_json::from_str::<GovernanceAuthorizationV1>(&encoded)
                .unwrap_err()
                .to_string()
                .contains("duplicate")
        );
    }
    #[test]
    fn unsigned_context_borrow_matches_the_original_clone_clear_oracle_for_every_field() {
        let (base, _) = fixture();
        let mut signed = base.clone();
        signed.signatures.insert("a".repeat(64), "b".repeat(128));
        let oracle = |outer: &GovernanceAuthorizationV1| {
            let mut unsigned = outer.clone();
            unsigned.signatures.clear();
            unsigned == base
        };
        assert!(oracle(&signed));
        assert_eq!(signed.same_unsigned_context(&base), oracle(&signed));
        macro_rules! changed {
            ($field:ident, $value:expr) => {{
                let mut different = signed.clone();
                different.$field = $value;
                assert!(!oracle(&different), stringify!($field));
                assert_eq!(
                    different.same_unsigned_context(&base),
                    oracle(&different),
                    stringify!($field)
                );
            }};
        }
        changed!(schema_version, 2);
        changed!(world_id, "other-world".into());
        changed!(chain_id, "other-chain".into());
        changed!(genesis_digest, "f".repeat(64));
        changed!(parent_position, 2);
        changed!(parent_record_id, "e".repeat(64));
        changed!(parent_state_root, "d".repeat(64));
        changed!(policy_digest, "c".repeat(64));
        changed!(controller_account_id, "other-controller".into());
        changed!(nonce, 2);
        changed!(valid_from_position, 3);
        changed!(valid_through_position, 4);
        let mut another_signature = signed.clone();
        another_signature.signatures.clear();
        another_signature
            .signatures
            .insert("c".repeat(64), "d".repeat(128));
        assert!(another_signature.same_unsigned_context(&base));
        assert!(signed.same_unsigned_context(&another_signature));
    }

    #[test]
    fn update_main_token_policy_is_bound_into_governance_signing_bytes() {
        let (proof, _) = fixture();
        let next = crate::world_action::MainTokenConfig::default();
        let policy_action = Action::UpdateMainTokenPolicy {
            proposal_id: 7,
            next: next.clone(),
        };
        let bytes = proof.signing_bytes(&policy_action).unwrap();
        let different_proposal = Action::UpdateMainTokenPolicy {
            proposal_id: 8,
            next,
        };
        assert_ne!(proof.signing_bytes(&different_proposal).unwrap(), bytes);
        let mut different_chain = proof.clone();
        different_chain.chain_id = "other-chain".into();
        assert_ne!(
            different_chain.signing_bytes(&policy_action).unwrap(),
            bytes
        );
        let unsupported = Action::ApplyMainTokenEpochIssuance {
            epoch_index: 1,
            actual_stake_ratio_bps: 6_000,
        };
        assert!(proof.signing_bytes(&unsupported).is_err());
    }
}
