//! Allocation operations of the one issuer/parent validation algorithm.
//! The Hot implementation preserves the existing unmetered API. Indexed
//! implementations retain concrete paid outputs; this trait grants no authority.
use super::*;
use oasis7_wasm_abi::CapabilityAuthorizationValidationError;
use std::ops::Deref;

pub(in crate::world) enum AuthorityKeyPurpose {
    Issuer,
    Record,
}
impl AuthorityKeyPurpose {
    pub(in crate::world) fn invalid_hex(&self) -> &'static str {
        match self {
            Self::Issuer => "issuer public key is invalid",
            Self::Record => "authority record public key is invalid hex",
        }
    }
    pub(in crate::world) fn invalid_length(&self) -> &'static str {
        match self {
            Self::Issuer => "issuer public key length is invalid",
            Self::Record => "authority record public key length is invalid",
        }
    }
    pub(in crate::world) fn invalid_point(&self) -> &'static str {
        match self {
            Self::Issuer => "issuer public key is invalid",
            Self::Record => "authority record public key is invalid",
        }
    }
}
pub(in crate::world) trait AuthorityValidationWork {
    type Error;
    type Message: AsRef<[u8]>;
    type BlockHash: AsRef<str>;
    type Grant: Deref<Target = CapabilityGrantV2>;
    type Visited;
    fn charge(&mut self, visits: u64, bytes: u64) -> Result<(), Self::Error>;
    fn block_hash(
        &mut self,
        block: &oasis7_world_state::consensus::TickBlock,
    ) -> Result<Self::BlockHash, Self::Error>;
    fn compare_texts(&mut self, texts: &[&str], passes: u64) -> Result<(), Self::Error> {
        let mut bytes = 0u64;
        for text in texts {
            bytes = bytes
                .checked_add(text.len() as u64)
                .ok_or_else(|| self.denied("authority comparison work overflow"))?;
        }
        let bytes = bytes
            .checked_mul(passes)
            .ok_or_else(|| self.denied("authority comparison work overflow"))?;
        self.charge(passes, bytes)
    }
    fn denied(&mut self, message: &'static str) -> Self::Error;
    fn missing_authority_field(&mut self, field: &'static str) -> Self::Error;
    fn proof(
        &mut self,
        world: &World,
        record: &CapabilityAuthorityRecord,
        proof: &crate::CapabilityAuthorityFinalityProof,
    ) -> Result<(), Self::Error>;
    fn public_key(
        &mut self,
        encoded: &str,
        purpose: AuthorityKeyPurpose,
    ) -> Result<VerifyingKey, Self::Error>;
    fn signature(&mut self, encoded: &str) -> Result<Signature, Self::Error>;
    fn body(
        &mut self,
        grant: &CapabilityGrantV2,
        label: &'static str,
    ) -> Result<Self::Message, Self::Error>;
    fn parent(&mut self, encoded: &serde_json::Value) -> Result<Self::Grant, Self::Error>;
    fn validate_parent(&mut self, grant: &CapabilityGrantV2) -> Result<(), Self::Error>;
    fn parent_hash_valid(&mut self, grant: &CapabilityGrantV2) -> Result<bool, Self::Error>;
    fn new_visited(&mut self) -> Result<Self::Visited, Self::Error>;
    fn insert_visited(
        &mut self,
        visited: &mut Self::Visited,
        key: &str,
    ) -> Result<bool, Self::Error>;
    fn scope_subset(
        &mut self,
        parent: &oasis7_wasm_abi::CapabilityScope,
        child: &oasis7_wasm_abi::CapabilityScope,
    ) -> Result<bool, Self::Error>;
    fn parent_binding_work(
        &mut self,
        parent: &CapabilityGrantV2,
        child: &CapabilityGrantV2,
    ) -> Result<(), Self::Error>;
    fn lookup(&mut self, count: usize, key: &str) -> Result<(), Self::Error> {
        let depth = (usize::BITS - count.max(1).leading_zeros()) as u64;
        let comparisons = 11 * depth;
        let bytes = (key.len() as u64)
            .checked_mul(2)
            .and_then(|n| n.checked_mul(comparisons))
            .ok_or_else(|| self.denied("authorization comparison overflow"))?;
        self.charge(comparisons, bytes)
    }
    fn text_equal(&mut self, a: &str, b: &str) -> Result<bool, Self::Error> {
        self.charge(1, (a.len() as u64).saturating_add(b.len() as u64))?;
        Ok(a == b)
    }
    fn optional_equal(
        &mut self,
        a: &Option<String>,
        b: &Option<String>,
    ) -> Result<bool, Self::Error> {
        self.charge(
            1,
            (a.as_ref().map_or(0, String::len) as u64)
                .saturating_add(b.as_ref().map_or(0, String::len) as u64),
        )?;
        Ok(a == b)
    }
}
pub(in crate::world) struct HotAuthorityValidation;
pub(in crate::world) struct HotGrant(CapabilityGrantV2);
impl Deref for HotGrant {
    type Target = CapabilityGrantV2;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl AuthorityValidationWork for HotAuthorityValidation {
    type Error = WorldError;
    type Message = Vec<u8>;
    type BlockHash = String;
    type Grant = HotGrant;
    type Visited = BTreeSet<String>;
    fn block_hash(
        &mut self,
        block: &oasis7_world_state::consensus::TickBlock,
    ) -> Result<String, WorldError> {
        Ok(block.block_hash())
    }
    fn compare_texts(&mut self, _: &[&str], _: u64) -> Result<(), WorldError> {
        Ok(())
    }
    fn charge(&mut self, _: u64, _: u64) -> Result<(), WorldError> {
        Ok(())
    }
    fn lookup(&mut self, _: usize, _: &str) -> Result<(), WorldError> {
        Ok(())
    }
    fn denied(&mut self, message: &'static str) -> WorldError {
        deny(message)
    }
    fn missing_authority_field(&mut self, field: &'static str) -> WorldError {
        deny(format!("authority record {field} is required"))
    }

    fn proof(
        &mut self,
        world: &World,
        record: &CapabilityAuthorityRecord,
        proof: &crate::CapabilityAuthorityFinalityProof,
    ) -> Result<(), WorldError> {
        world.verify_capability_authority_finality_proof(record, proof)
    }
    fn public_key(
        &mut self,
        encoded: &str,
        purpose: AuthorityKeyPurpose,
    ) -> Result<VerifyingKey, WorldError> {
        let bytes = hex::decode(encoded.trim()).map_err(|_| deny(purpose.invalid_hex()))?;
        let bytes: [u8; 32] = bytes
            .try_into()
            .map_err(|_| deny(purpose.invalid_length()))?;
        VerifyingKey::from_bytes(&bytes).map_err(|_| deny(purpose.invalid_point()))
    }
    fn signature(&mut self, encoded: &str) -> Result<Signature, WorldError> {
        let bytes = hex::decode(encoded).map_err(|_| deny("issuer signature is invalid hex"))?;
        let bytes: [u8; 64] = bytes
            .try_into()
            .map_err(|_| deny("issuer signature length is invalid"))?;
        Ok(Signature::from_bytes(&bytes))
    }
    fn body(
        &mut self,
        grant: &CapabilityGrantV2,
        label: &'static str,
    ) -> Result<Vec<u8>, WorldError> {
        grant
            .canonical_body_bytes()
            .map_err(|error| deny(format!("{label}: {error}")))
    }
    fn parent(&mut self, encoded: &serde_json::Value) -> Result<HotGrant, WorldError> {
        serde_json::from_value(encoded.clone())
            .map(HotGrant)
            .map_err(|_| deny("parent grant is malformed"))
    }
    fn validate_parent(&mut self, grant: &CapabilityGrantV2) -> Result<(), WorldError> {
        grant
            .validate()
            .map_err(|error| deny(format!("parent grant validation: {error}")))
    }
    fn parent_hash_valid(&mut self, grant: &CapabilityGrantV2) -> Result<bool, WorldError> {
        Ok(grant
            .body_hash_matches()
            .map_err(|error| deny(format!("parent grant body hash: {error}")))?
            && grant
                .expected_grant_id()
                .map_err(|error| deny(format!("parent grant id hash: {error}")))?
                == grant.grant_id)
    }
    fn new_visited(&mut self) -> Result<BTreeSet<String>, WorldError> {
        Ok(BTreeSet::new())
    }
    fn insert_visited(
        &mut self,
        visited: &mut BTreeSet<String>,
        key: &str,
    ) -> Result<bool, WorldError> {
        Ok(visited.insert(key.to_owned()))
    }
    fn scope_subset(
        &mut self,
        parent: &oasis7_wasm_abi::CapabilityScope,
        child: &oasis7_wasm_abi::CapabilityScope,
    ) -> Result<bool, WorldError> {
        Ok(parent.contains_subset(child))
    }
    fn parent_binding_work(
        &mut self,
        _: &CapabilityGrantV2,
        _: &CapabilityGrantV2,
    ) -> Result<(), WorldError> {
        Ok(())
    }
}
