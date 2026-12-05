//! Temporary ownership accounting for the existing finality validation kernel.
//! This does not establish authority and never changes or resets a context.
use crate::world::effect_event_stage::StageError;
use crate::{GovernanceValidatorAdmissionRecord, WorldError};
use oasis7_proto::memory_budget::{
    MemoryClass, MemoryReservation, ReservedValue, requested_btree_bytes,
};
use oasis7_world_state::control_page_cbor::ControlPageContext;
use std::{collections::BTreeMap, mem::size_of};

pub(in crate::world) enum Message {
    Hot(Vec<u8>),
    Paid(ReservedValue<Vec<u8>>),
}
impl AsRef<[u8]> for Message {
    fn as_ref(&self) -> &[u8] {
        match self {
            Self::Hot(bytes) => bytes,
            Self::Paid(bytes) => bytes,
        }
    }
}

pub(in crate::world) struct Admission<'a, 'io, C> {
    ctx: Option<&'a mut ControlPageContext<'io, C>>,
    failure: Option<StageError>,
    // All values allocated by the kernel are local and die before this owner.
    fee: Option<MemoryReservation>,
}
impl Admission<'static, 'static, fn() -> bool> {
    pub(in crate::world) fn hot() -> Self {
        Self {
            ctx: None,
            failure: None,
            fee: None,
        }
    }
}
impl<'a, 'io, C: FnMut() -> bool> Admission<'a, 'io, C> {
    pub(in crate::world) fn paid(
        ctx: &'a mut ControlPageContext<'io, C>,
    ) -> Result<Self, StageError> {
        ctx.qualify_owned_control_allocations()?;
        // The escaping error object is a concrete output slot; its String
        // children are admitted separately at each exact formatting site.
        let fee = ctx
            .memory_budget()
            .reserve(size_of::<WorldError>(), MemoryClass::Ordinary)?;
        Ok(Self {
            ctx: Some(ctx),
            failure: None,
            fee: Some(fee),
        })
    }
    fn fail(&mut self, error: StageError) -> WorldError {
        if self.failure.is_none() {
            self.failure = Some(error);
        }
        WorldError::JournalMismatch
    }
    pub(in crate::world) fn work(&mut self, visits: u64, bytes: u64) -> Result<(), WorldError> {
        if self.failure.is_some() {
            return Err(WorldError::JournalMismatch);
        }
        if let Some(ctx) = &mut self.ctx {
            if let Err(error) = ctx.charge_work(visits, bytes) {
                return Err(self.fail(StageError::Control(error)));
            }
        }
        Ok(())
    }
    pub(in crate::world) fn texts_work(
        &mut self,
        visits: u64,
        texts: &[&str],
    ) -> Result<(), WorldError> {
        let mut bytes = 0usize;
        for text in texts {
            bytes = self.checked(bytes.checked_add(text.len()))?;
        }
        self.work(visits, bytes as u64)
    }
    pub(in crate::world) fn depth(&mut self, depth: usize) -> Result<(), WorldError> {
        if self.failure.is_some() {
            return Err(WorldError::JournalMismatch);
        }
        if let Some(ctx) = &mut self.ctx {
            if let Err(error) = ctx.charge_work_at_depth(1, 0, depth) {
                return Err(self.fail(StageError::Control(error)));
            }
        }
        Ok(())
    }
    pub(in crate::world) fn reserve(&mut self, bytes: usize) -> Result<(), WorldError> {
        if self.failure.is_some() {
            return Err(WorldError::JournalMismatch);
        }
        let Some(ctx) = &mut self.ctx else {
            return Ok(());
        };
        let mut fee = match ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary) {
            Ok(fee) => fee,
            Err(error) => return Err(self.fail(StageError::Memory(error))),
        };
        if let Some(held) = &mut self.fee {
            if let Err(error) = held.merge(&mut fee) {
                return Err(self.fail(StageError::Invalid(error)));
            }
        } else {
            self.fee = Some(fee);
        }
        Ok(())
    }
    pub(in crate::world) fn checked(&mut self, value: Option<usize>) -> Result<usize, WorldError> {
        value.ok_or_else(|| self.fail(StageError::Invalid("finality allocation overflow")))
    }
    pub(in crate::world) fn tree<K, V>(&mut self, entries: usize) -> Result<(), WorldError> {
        let bytes = self.checked(requested_btree_bytes::<K, V>(entries))?;
        self.reserve(bytes)
    }
    pub(in crate::world) fn text(&mut self, text: &str) -> Result<(), WorldError> {
        self.work(1, text.len() as u64)?;
        self.reserve(text.len())
    }
    pub(in crate::world) fn lookup(
        &mut self,
        entries: usize,
        key_bytes: usize,
    ) -> Result<(), WorldError> {
        // Every nonleaf BTree node has >= two children; bit_length(n) bounds
        // path nodes. Each node has at most eleven key comparisons. Admit
        // both sides of every string comparison before entering std's lookup.
        let nodes = (usize::BITS - entries.max(1).leading_zeros()) as usize;
        let comparisons = self.checked(nodes.checked_mul(11))?;
        let visits = self.checked(comparisons.checked_add(nodes))?;
        let bytes = self.checked(
            key_bytes
                .checked_mul(2)
                .and_then(|n| n.checked_mul(comparisons)),
        )?;
        self.work(visits as u64, bytes as u64)
    }
    pub(in crate::world) fn sort_records<T, F>(
        &mut self,
        records: &mut [&T],
        key: F,
    ) -> Result<(), WorldError>
    where
        F: for<'v> Fn(&'v T) -> Result<(u64, &'v str), WorldError>,
    {
        for root in (0..records.len() / 2).rev() {
            self.sift_records(records, root, &key)?;
        }
        for end in (1..records.len()).rev() {
            self.work(1, (2 * size_of::<&T>()) as u64)?;
            records.swap(0, end);
            self.sift_records(&mut records[..end], 0, &key)?;
        }
        Ok(())
    }
    fn record_less<T, F>(&mut self, left: &T, right: &T, key: &F) -> Result<bool, WorldError>
    where
        F: for<'v> Fn(&'v T) -> Result<(u64, &'v str), WorldError>,
    {
        self.work(3, 16)?;
        let (left_generation, left_id) = key(left)?;
        let (right_generation, right_id) = key(right)?;
        match left_generation.cmp(&right_generation) {
            std::cmp::Ordering::Less => Ok(true),
            std::cmp::Ordering::Greater => Ok(false),
            std::cmp::Ordering::Equal => {
                self.texts_work(1, &[left_id, right_id])?;
                Ok(left_id < right_id)
            }
        }
    }
    fn sift_records<T, F>(
        &mut self,
        records: &mut [&T],
        mut root: usize,
        key: &F,
    ) -> Result<(), WorldError>
    where
        F: for<'v> Fn(&'v T) -> Result<(u64, &'v str), WorldError>,
    {
        while root < records.len() / 2 {
            self.work(1, 0)?;
            let mut child = root * 2 + 1;
            if child + 1 < records.len()
                && self.record_less(records[child], records[child + 1], key)?
            {
                child += 1;
            }
            if !self.record_less(records[root], records[child], key)? {
                break;
            }
            self.work(1, (2 * size_of::<&T>()) as u64)?;
            records.swap(root, child);
            root = child;
        }
        Ok(())
    }
    pub(in crate::world) fn canonical<T: serde::Serialize>(
        &mut self,
        value: &T,
    ) -> Result<Message, WorldError> {
        if let Some(ctx) = &mut self.ctx {
            match ctx.canonical_bytes(value, usize::MAX) {
                Ok(bytes) => Ok(Message::Paid(bytes)),
                Err(error) => Err(self.fail(StageError::Control(error))),
            }
        } else {
            oasis7_wasm_abi::encode_canonical_cbor(value)
                .map(Message::Hot)
                .map_err(|error| self.error(true, format_args!("{error}")))
        }
    }
    pub(in crate::world) fn serde_cbor<T: serde::Serialize>(
        &mut self,
        value: &T,
    ) -> Result<Message, WorldError> {
        if let Some(ctx) = &mut self.ctx {
            match ctx.serde_cbor_bytes(value, usize::MAX) {
                Ok(bytes) => Ok(Message::Paid(bytes)),
                Err(error) => Err(self.fail(StageError::Control(error))),
            }
        } else {
            serde_cbor::to_vec(value)
                .map(Message::Hot)
                .map_err(|error| self.error(true, format_args!("{error}")))
        }
    }
    pub(in crate::world) fn error(
        &mut self,
        policy: bool,
        args: std::fmt::Arguments<'_>,
    ) -> WorldError {
        struct Counter<'w, 'a, 'io, C> {
            owner: &'w mut Admission<'a, 'io, C>,
            bytes: usize,
        }
        impl<C: FnMut() -> bool> std::fmt::Write for Counter<'_, '_, '_, C> {
            fn write_str(&mut self, text: &str) -> std::fmt::Result {
                self.owner
                    .work(1, text.len() as u64)
                    .map_err(|_| std::fmt::Error)?;
                self.bytes = self
                    .owner
                    .checked(self.bytes.checked_add(text.len()))
                    .map_err(|_| std::fmt::Error)?;
                Ok(())
            }
        }
        let mut count = Counter {
            owner: self,
            bytes: 0,
        };
        if std::fmt::write(&mut count, args).is_err() {
            return WorldError::JournalMismatch;
        }
        let bytes = count.bytes;
        if self.reserve(bytes).is_err() || self.work(1, bytes as u64).is_err() {
            return WorldError::JournalMismatch;
        }
        let mut reason = String::with_capacity(bytes);
        if std::fmt::write(&mut reason, args).is_err() {
            return self.fail(StageError::Invalid("finality error formatting"));
        }
        if policy {
            WorldError::GovernancePolicyInvalid { reason }
        } else {
            WorldError::GovernanceFinalityInvalid { reason }
        }
    }
    pub(in crate::world) fn formatted(
        &mut self,
        args: std::fmt::Arguments<'_>,
    ) -> Result<Message, WorldError> {
        struct Count<'a> {
            bytes: usize,
            work: &'a mut dyn FnMut(u64, u64) -> Result<(), WorldError>,
        }
        impl std::fmt::Write for Count<'_> {
            fn write_str(&mut self, text: &str) -> std::fmt::Result {
                (self.work)(1, text.len() as u64).map_err(|_| std::fmt::Error)?;
                self.bytes = self.bytes.checked_add(text.len()).ok_or(std::fmt::Error)?;
                Ok(())
            }
        }
        let mut charge = |v, b| self.work(v, b);
        let mut count = Count {
            bytes: 0,
            work: &mut charge,
        };
        if std::fmt::write(&mut count, args).is_err() {
            return Err(WorldError::JournalMismatch);
        }
        let bytes = count.bytes;
        self.work(1, bytes as u64)?;
        let fee = if let Some(ctx) = &mut self.ctx {
            match ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary) {
                Ok(fee) => Some(fee),
                Err(error) => return Err(self.fail(StageError::Memory(error))),
            }
        } else {
            None
        };
        let mut output = String::with_capacity(bytes);
        std::fmt::write(&mut output, args)
            .map_err(|_| self.fail(StageError::Invalid("finality payload formatting")))?;
        let output = output.into_bytes();
        Ok(match fee {
            Some(fee) => Message::Paid(fee.retain(output)),
            None => Message::Hot(output),
        })
    }
    pub(in crate::world) fn authorization_error(
        &mut self,
        args: std::fmt::Arguments<'_>,
    ) -> WorldError {
        match self.error(true, args) {
            WorldError::GovernancePolicyInvalid { reason } => {
                WorldError::CapabilityAuthorizationDenied { reason }
            }
            error => error,
        }
    }
    pub(in crate::world) fn eq(&mut self, left: &str, right: &str) -> Result<bool, WorldError> {
        let bytes = self.checked(left.len().checked_add(right.len()))?;
        self.work(1, bytes as u64)?;
        Ok(left == right)
    }
    pub(in crate::world) fn hash<T: serde::Serialize>(
        &mut self,
        value: &T,
    ) -> Result<String, WorldError> {
        use sha2::{Digest, Sha256};
        let encoded = self.canonical(value)?;
        self.work(
            1 + (encoded.as_ref().len() as u64).div_ceil(64),
            encoded.as_ref().len() as u64,
        )?;
        self.reserve(64)?;
        Ok(hex::encode(Sha256::digest(encoded.as_ref())))
    }
    pub(in crate::world) fn domain_hash_serde<T: serde::Serialize>(
        &mut self,
        value: &T,
        domain: &str,
    ) -> Result<String, WorldError> {
        use sha2::{Digest, Sha256};
        // Registry root -> bindings/stakes map -> scalar key/value.
        self.depth(2)?;
        let encoded = self.serde_cbor(value)?;
        let length = self.checked(
            encoded
                .as_ref()
                .len()
                .checked_add(domain.len())
                .and_then(|n| n.checked_add(16)),
        )?;
        self.work(4 + (length as u64).div_ceil(64), length as u64)?;
        let mut hash = Sha256::new();
        hash.update((domain.len() as u64).to_be_bytes());
        hash.update(domain.as_bytes());
        hash.update((encoded.as_ref().len() as u64).to_be_bytes());
        hash.update(encoded.as_ref());
        self.reserve(64)?;
        Ok(hex::encode(hash.finalize()))
    }
    pub(in crate::world) fn hex(&mut self, value: &str) -> Result<(), WorldError> {
        self.work(1, value.len() as u64)?;
        self.reserve(value.len() / 2)
    }
    pub(in crate::world) fn normalization(
        &mut self,
        registry: &crate::GovernanceFinalitySignerRegistry,
    ) -> Result<(), WorldError> {
        self.text(&registry.slot_id)?;
        self.tree::<String, String>(registry.signer_bindings.len())?;
        self.tree::<String, ()>(registry.signer_bindings.len())?;
        self.tree::<String, u64>(
            registry
                .signer_bindings
                .len()
                .checked_add(registry.validator_stakes.len())
                .ok_or(WorldError::JournalMismatch)?,
        )?;
        for (key, value) in &registry.signer_bindings {
            self.lookup(registry.signer_bindings.len(), key.len())?;
            self.lookup(registry.signer_bindings.len(), value.len())?;
            self.texts_work(2, &[key, value])?; // trimming before each new String
            self.text(key)?;
            self.text(value)?;
            self.text(value)?;
            self.text(key)?; // default-stake entry key, including occupied entry
        }
        for key in registry.validator_stakes.keys() {
            self.lookup(registry.signer_bindings.len(), key.len())?;
            self.texts_work(1, &[key])?;
            self.text(key)?;
        }
        Ok(())
    }
    pub(in crate::world) fn authorization(
        &mut self,
        value: &oasis7_agent_api::world_action::GovernanceAuthorizationV1,
        cloned: bool,
    ) -> Result<(), WorldError> {
        self.depth(if value.signatures.is_empty() { 1 } else { 2 })?;
        let oasis7_agent_api::world_action::GovernanceAuthorizationV1 {
            schema_version: _,
            world_id,
            chain_id,
            genesis_digest,
            parent_position: _,
            parent_record_id,
            parent_state_root,
            policy_digest,
            controller_account_id,
            nonce: _,
            valid_from_position: _,
            valid_through_position: _,
            signatures,
        } = value;
        self.work(6, 0)?;
        for text in [
            world_id,
            chain_id,
            genesis_digest,
            parent_record_id,
            parent_state_root,
            policy_digest,
            controller_account_id,
        ] {
            self.work(1, text.len() as u64)?;
            if cloned {
                self.text(text)?;
            }
        }
        if cloned {
            self.tree::<String, String>(signatures.len())?;
        }
        for (key, signature) in signatures {
            self.work(2, (key.len() + signature.len()) as u64)?;
            if cloned {
                self.text(key)?;
                self.text(signature)?;
            }
        }
        Ok(())
    }
    pub(in crate::world) fn admitted_body(
        &mut self,
        value: &oasis7_agent_api::world_action::FinalityKeyRotationBodyV1,
    ) -> Result<(), WorldError> {
        self.depth(if value.authorization.signatures.is_empty() {
            2
        } else {
            3
        })?;
        let oasis7_agent_api::world_action::FinalityKeyRotationBodyV1 {
            schema_version: _,
            authorization,
            rotation_id,
            candidate_id,
            node_id,
            expected_generation: _,
            old_public_key_hex,
            new_public_key_hex,
            decision_height: _,
            activation_height: _,
            target_epoch: _,
        } = value;
        self.authorization(authorization, false)?;
        self.work(10, 0)?;
        for text in [
            rotation_id,
            candidate_id,
            node_id,
            old_public_key_hex,
            new_public_key_hex,
        ] {
            self.work(1, text.len() as u64)?;
        }
        self.work(
            1,
            (old_public_key_hex.len() + new_public_key_hex.len()) as u64,
        )
    }
    pub(in crate::world) fn bootstrap_body(
        &mut self,
        value: &oasis7_agent_api::world_action::BootstrapFinalityKeyRotationBodyV1,
    ) -> Result<(), WorldError> {
        self.depth(if value.authorization.signatures.is_empty() {
            2
        } else {
            3
        })?;
        let oasis7_agent_api::world_action::BootstrapFinalityKeyRotationBodyV1 {
            schema_version: _,
            authorization,
            rotation_id,
            node_id,
            bootstrap_registry_digest_hex,
            bootstrap_public_key_hex,
            expected_generation: _,
            old_public_key_hex,
            new_public_key_hex,
            decision_height: _,
            activation_height: _,
            target_epoch: _,
        } = value;
        self.authorization(authorization, false)?;
        self.work(10, 0)?;
        for text in [
            rotation_id,
            node_id,
            bootstrap_registry_digest_hex,
            bootstrap_public_key_hex,
            old_public_key_hex,
            new_public_key_hex,
        ] {
            self.work(1, text.len() as u64)?;
        }
        self.work(
            1,
            (old_public_key_hex.len() + new_public_key_hex.len()) as u64,
        )
    }
    pub(in crate::world) fn framed<T: serde::Serialize>(
        &mut self,
        body: &T,
        domain: &str,
        maximum: usize,
    ) -> Result<Message, WorldError> {
        let encoded = self.serde_cbor(body)?;
        let size = self.checked(
            16usize
                .checked_add(domain.len())
                .and_then(|n| n.checked_add(encoded.as_ref().len())),
        )?;
        if size > maximum {
            return Err(self.error(true, format_args!("rotation preimage byte capacity")));
        }
        self.work(4, (domain.len() + encoded.as_ref().len() + 16) as u64)?;
        let fee = if let Some(ctx) = &mut self.ctx {
            match ctx.memory_budget().reserve(size, MemoryClass::Ordinary) {
                Ok(fee) => Some(fee),
                Err(error) => return Err(self.fail(StageError::Memory(error))),
            }
        } else {
            None
        };
        let mut output = Vec::with_capacity(size);
        output.extend_from_slice(&(domain.len() as u64).to_be_bytes());
        output.extend_from_slice(domain.as_bytes());
        output.extend_from_slice(&(encoded.as_ref().len() as u64).to_be_bytes());
        output.extend_from_slice(encoded.as_ref());
        Ok(match fee {
            Some(fee) => Message::Paid(fee.retain(output)),
            None => Message::Hot(output),
        })
    }
    pub(in crate::world) fn admissions(
        &mut self,
        values: &BTreeMap<String, GovernanceValidatorAdmissionRecord>,
    ) -> Result<(), WorldError> {
        self.tree::<String, GovernanceValidatorAdmissionRecord>(values.len())?;
        for (key, record) in values {
            self.work(16, size_of::<GovernanceValidatorAdmissionRecord>() as u64)?;
            self.text(key)?;
            let GovernanceValidatorAdmissionRecord {
                candidate_id,
                node_id,
                finality_signer_public_key,
                stake: _,
                operator_owner,
                public_manifest_hash,
                requested_at_epoch: _,
                last_transition_tick: _,
                approved_at_epoch: _,
                activation_epoch: _,
                status: _,
                revoked_at_epoch: _,
                revocation_reason,
            } = record;
            for text in [
                candidate_id,
                node_id,
                finality_signer_public_key,
                operator_owner,
                public_manifest_hash,
            ] {
                self.text(text)?;
            }
            if let Some(reason) = revocation_reason {
                self.text(reason)?;
            }
        }
        Ok(())
    }
    pub(in crate::world) fn registry(
        &mut self,
        registry: &crate::GovernanceFinalitySignerRegistry,
    ) -> Result<(), WorldError> {
        let crate::GovernanceFinalitySignerRegistry {
            slot_id,
            threshold: _,
            threshold_bps: _,
            signer_bindings,
            validator_stakes,
        } = registry;
        self.text(slot_id)?;
        self.tree::<String, String>(signer_bindings.len())?;
        for (key, value) in signer_bindings {
            self.text(key)?;
            self.text(value)?;
        }
        self.tree::<String, u64>(validator_stakes.len())?;
        for key in validator_stakes.keys() {
            self.text(key)?;
        }
        Ok(())
    }
    pub(in crate::world) fn scratch<T>(&mut self, entries: usize) -> Result<(), WorldError> {
        let bytes = self.checked(entries.checked_mul(size_of::<T>()))?;
        self.reserve(bytes)
    }
    /// Called only after all kernel temporaries have unwound. On failure the
    /// error remains owned before its reservation; no bare error escapes.
    pub(in crate::world) fn finish(
        mut self,
        result: Result<(), WorldError>,
    ) -> Result<(), StageError> {
        if let Some(error) = self.failure.take() {
            drop(result);
            return Err(error);
        }
        match result {
            Ok(()) => Ok(()),
            Err(error) => match self.fee.take() {
                Some(fee) => Err(StageError::PaidWorld { error, _fee: fee }),
                None => Err(StageError::World(error)),
            },
        }
    }
}
